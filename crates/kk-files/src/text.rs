//! Reading and saving text without changing anything the user did not change.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use kk_ipc::{Encoding, FileKind, FileText, Saving};
use serde::{Deserialize, Serialize};

use crate::{FileError, failed, key, resolve};

/// Larger files open in part and cannot be changed.
const MAX_EDITED: usize = 5 * 1024 * 1024;
const MAX_IMAGE: u64 = 15 * 1024 * 1024;
const MAX_PICTURE: u64 = 8 * 1024 * 1024;
const MAX_BACKUPS: usize = 500;

/// Tells versions of a file apart.
fn stamp(bytes: &[u8]) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    format!("{:x}-{:016x}", bytes.len(), hasher.finish())
}

fn image_type(path: &Path) -> Option<&'static str> {
    let end = path.extension()?.to_string_lossy().to_lowercase();
    Some(match end.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        _ => return None,
    })
}

/// What the characters 0x80 to 0x9F of the old Western Windows encoding mean.
const WESTERN: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}',
    '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

fn decode(bytes: &[u8]) -> (String, Encoding) {
    let wide = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
        let units = rest.as_chunks::<2>().0.iter().map(|pair| unit(*pair));
        char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
    };
    if let Some(rest) = bytes.strip_prefix(b"\xff\xfe") {
        return (wide(rest, u16::from_le_bytes), Encoding::Utf16le);
    }
    if let Some(rest) = bytes.strip_prefix(b"\xfe\xff") {
        return (wide(rest, u16::from_be_bytes), Encoding::Utf16be);
    }
    let (rest, encoding) = match bytes.strip_prefix(b"\xef\xbb\xbf") {
        Some(rest) => (rest, Encoding::Utf8bom),
        None => (bytes, Encoding::Utf8),
    };
    if let Ok(text) = std::str::from_utf8(rest) {
        return (text.into(), encoding);
    }
    let western = |byte: &u8| match byte {
        0x80..=0x9f => WESTERN.get(usize::from(byte - 0x80)).copied().unwrap_or_default(),
        _ => char::from(*byte),
    };
    (bytes.iter().map(western).collect(), Encoding::Western)
}

fn encode(text: &str, encoding: Encoding) -> Result<Vec<u8>, FileError> {
    let wide = |bytes: fn(u16) -> [u8; 2]| {
        std::iter::once(0xfeff).chain(text.encode_utf16()).flat_map(bytes).collect()
    };
    Ok(match encoding {
        Encoding::Utf8 => text.as_bytes().to_vec(),
        Encoding::Utf8bom => [b"\xef\xbb\xbf", text.as_bytes()].concat(),
        Encoding::Utf16le => wide(u16::to_le_bytes),
        Encoding::Utf16be => wide(u16::to_be_bytes),
        Encoding::Western => {
            let byte = |char: char| match WESTERN.iter().position(|other| *other == char) {
                Some(at) => Ok(0x80 + at as u8),
                None => match u8::try_from(u32::from(char)) {
                    Ok(byte) if !(0x80..0xa0).contains(&byte) => Ok(byte),
                    _ => Err(FileError::Encoding),
                },
            };
            text.chars().map(byte).collect::<Result<_, _>>()?
        }
    })
}

/// A picture that Claude looked at, for the chat. Only an image file is read, whatever the
/// folder, and a large one is not, because the chat shows it small.
pub fn picture(path: &Path) -> Result<String, FileError> {
    let failed_to_read = || failed(path, "read");
    let kind = image_type(path).filter(|_| path.is_absolute());
    let kind = kind.ok_or_else(|| failed_to_read()(io::Error::other("it is not a picture")))?;
    let file = File::open(path).map_err(failed_to_read())?;
    let about = file.metadata().map_err(failed_to_read())?;
    if !about.is_file() || about.len() > MAX_PICTURE {
        return Err(failed_to_read()(io::Error::other("it is too large to show")));
    }
    let mut bytes = Vec::new();
    file.take(MAX_PICTURE).read_to_end(&mut bytes).map_err(failed_to_read())?;
    Ok(format!("data:{kind};base64,{}", BASE64_STANDARD.encode(&bytes)))
}

/// Reads a file for the editor. The text always has plain `\n` line ends.
pub fn read(root: &Path, inner: &str) -> Result<FileText, FileError> {
    let path = resolve(root, inner)?;
    let failed_to_read = || failed(&path, "read");
    let file = File::open(&path).map_err(failed_to_read())?;
    let about = file.metadata().map_err(failed_to_read())?;
    if about.is_dir() {
        let folder = io::Error::new(io::ErrorKind::IsADirectory, "it is a folder");
        return Err(failed_to_read()(folder));
    }
    let mut result = FileText { size: about.len(), ..FileText::default() };
    if let Some(kind) = image_type(&path).filter(|_| about.len() <= MAX_IMAGE) {
        let mut bytes = Vec::new();
        file.take(MAX_IMAGE).read_to_end(&mut bytes).map_err(failed_to_read())?;
        result.kind = FileKind::Image;
        result.stamp = stamp(&bytes);
        result.text = format!("data:{kind};base64,{}", BASE64_STANDARD.encode(&bytes));
        return Ok(result);
    }
    let mut bytes = Vec::new();
    file.take(MAX_EDITED as u64 + 1).read_to_end(&mut bytes).map_err(failed_to_read())?;
    result.stamp = stamp(&bytes);
    if bytes.len() > MAX_EDITED {
        result.cut = true;
        // Ends with a whole line, which is also never inside a character.
        let end = bytes.iter().rposition(|byte| *byte == b'\n').unwrap_or(MAX_EDITED);
        bytes.truncate(end);
    }
    let wide = bytes.starts_with(b"\xff\xfe") || bytes.starts_with(b"\xfe\xff");
    if !wide && bytes.iter().take(8000).any(|byte| *byte == 0) {
        result.kind = FileKind::Binary;
        return Ok(result);
    }
    let (text, encoding) = decode(&bytes);
    let ends = text.matches('\n').count();
    result.crlf = text.matches("\r\n").count() * 2 > ends;
    result.encoding = encoding;
    result.text = text.replace("\r\n", "\n");
    result.read_only = result.cut || about.permissions().readonly();
    Ok(result)
}

/// Saves a file if it is still the version the editor knows. Returns the new version, or `None`
/// if the file was changed meanwhile; then nothing is written.
pub fn write(root: &Path, inner: &str, saving: &Saving) -> Result<Option<String>, FileError> {
    let path = resolve(root, inner)?;
    let failed_to_save = || failed(&path, "saved");
    let text = saving.text.replace("\r\n", "\n");
    let text = if saving.crlf { text.replace('\n', "\r\n") } else { text };
    let new = encode(&text, saving.encoding)?;
    let old = match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(failed_to_save()(error)),
    };
    // A file that was read only in part has a version that never fits, so it cannot be cut off.
    let current = old.as_deref().map(stamp);
    if !saving.force && current != saving.stamp {
        return Ok(None);
    }
    let Some(old) = old else {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(failed_to_save())?;
        }
        std::fs::write(&path, &new).map_err(failed_to_save())?;
        return Ok(Some(stamp(&new)));
    };
    // Written in place, so that permissions, links and anything else about the file stay. The old
    // content is put back if this fails; its room on the disk is still there.
    let mut file = OpenOptions::new().write(true).open(&path).map_err(failed_to_save())?;
    let mut replace = |bytes: &[u8]| {
        file.seek(SeekFrom::Start(0))?;
        file.write_all(bytes)?;
        file.set_len(bytes.len() as u64)?;
        file.sync_data()
    };
    if let Err(error) = replace(&new) {
        if let Err(error) = replace(&old) {
            tracing::error!(%error, "a file could not be put back");
        }
        return Err(failed_to_save()(error));
    }
    Ok(Some(stamp(&new)))
}

#[derive(Serialize, Deserialize)]
struct Backup {
    /// For someone who looks for lost text in the folder.
    path: String,
    stamp: Option<String>,
    text: String,
}

/// Unsaved text, kept so that a crash loses nothing.
#[derive(Debug, Clone)]
pub struct Backups {
    folder: PathBuf,
}

impl Backups {
    pub fn new(data: &Path) -> Self {
        Self { folder: data.join("backups") }
    }

    /// Keeps the unsaved text of a file, or forgets it with `None`.
    pub fn set(
        &self,
        project: &str,
        path: &str,
        unsaved: Option<(String, Option<String>)>,
    ) -> io::Result<()> {
        let file = self.folder.join(key(project, path));
        let Some((text, stamp)) = unsaved else {
            return match std::fs::remove_file(file) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            };
        };
        std::fs::create_dir_all(&self.folder)?;
        if !file.exists() && std::fs::read_dir(&self.folder)?.count() >= MAX_BACKUPS {
            return Err(io::Error::other("too many files have unsaved changes"));
        }
        let temporary = file.with_extension("tmp");
        let backup = Backup { path: path.into(), stamp, text };
        std::fs::write(&temporary, serde_json::to_vec(&backup)?)?;
        std::fs::rename(temporary, file)
    }

    /// The unsaved text and the version it is based on.
    pub fn get(&self, project: &str, path: &str) -> Option<(String, Option<String>)> {
        let bytes = std::fs::read(self.folder.join(key(project, path))).ok()?;
        let backup: Backup = serde_json::from_slice(&bytes).ok()?;
        Some((backup.text, backup.stamp))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Temporary;

    fn saving(file: &FileText, text: &str) -> Saving {
        Saving {
            text: text.into(),
            stamp: Some(file.stamp.clone()),
            crlf: file.crlf,
            encoding: file.encoding,
            force: false,
        }
    }

    #[test]
    fn encodings_and_line_ends_survive() {
        let root = Temporary::new("encodings");
        let wide: Vec<u8> =
            "\u{feff}a\r\nاردو\r\n".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let cases: [(&[u8], &str, Encoding, bool); 5] = [
            (b"a\nb\n", "a\nb\n", Encoding::Utf8, false),
            (b"\xef\xbb\xbfa\r\nb", "a\nb", Encoding::Utf8bom, true),
            (&wide, "a\nاردو\n", Encoding::Utf16le, true),
            (b"caf\xe9 \x80\n", "café €\n", Encoding::Western, false),
            (b"", "", Encoding::Utf8, false),
        ];
        for (bytes, text, encoding, crlf) in cases {
            root.put("f.txt", bytes);
            let file = read(&root, "f.txt").unwrap();
            assert_eq!((file.text.as_str(), file.encoding, file.crlf), (text, encoding, crlf));
            assert!(write(&root, "f.txt", &saving(&file, text)).unwrap().is_some());
            assert_eq!(std::fs::read(root.join("f.txt")).unwrap(), bytes);
        }
    }

    #[test]
    fn changes_by_others_are_never_overwritten() {
        let root = Temporary::new("conflict");
        root.put("f.txt", "one two three");
        let file = read(&root, "f.txt").unwrap();
        root.put("f.txt", "changed");
        assert_eq!(write(&root, "f.txt", &saving(&file, "mine")).unwrap(), None);
        assert_eq!(std::fs::read(root.join("f.txt")).unwrap(), b"changed");
        let forced = Saving { force: true, ..saving(&file, "mine") };
        let new = write(&root, "f.txt", &forced).unwrap();
        assert_eq!(new, Some(read(&root, "f.txt").unwrap().stamp));
        assert_eq!(std::fs::read(root.join("f.txt")).unwrap(), b"mine");
        // A file that was deleted is not brought back without asking.
        std::fs::remove_file(root.join("f.txt")).unwrap();
        assert_eq!(write(&root, "f.txt", &saving(&file, "mine")).unwrap(), None);
        let new = Saving { stamp: None, ..saving(&file, "mine") };
        assert!(write(&root, "f.txt", &new).unwrap().is_some());
    }

    #[test]
    fn text_that_does_not_fit_the_encoding_is_refused() {
        let root = Temporary::new("western");
        root.put("f.txt", b"caf\xe9");
        let file = read(&root, "f.txt").unwrap();
        let result = write(&root, "f.txt", &saving(&file, "اردو"));
        assert!(matches!(result, Err(FileError::Encoding)));
        assert_eq!(std::fs::read(root.join("f.txt")).unwrap(), b"caf\xe9");
    }

    #[test]
    fn large_binary_and_image_files_are_recognised() {
        let root = Temporary::new("kinds");
        root.put("big.log", "0123456789\n".repeat(600_000));
        let big = read(&root, "big.log").unwrap();
        assert!(big.cut && big.read_only && big.text.ends_with('9'));
        assert_eq!(write(&root, "big.log", &saving(&big, "x")).unwrap(), None);
        root.put("a.bin", b"MZ\0\0");
        assert_eq!(read(&root, "a.bin").unwrap().kind, FileKind::Binary);
        root.put("a.PNG", b"\x89PNG");
        assert!(read(&root, "a.PNG").unwrap().text.starts_with("data:image/png;base64,iVBO"));
        assert!(read(&root, "").is_err());
    }

    #[test]
    fn a_picture_is_shown_only_for_a_full_path_to_an_image() {
        let root = Temporary::new("picture");
        root.put("a.png", b"\x89PNG");
        root.put("notes.txt", "secret");
        let full = root.join("a.png");
        assert!(picture(&full).unwrap().starts_with("data:image/png;base64,"));
        assert!(picture(&root.join("notes.txt")).is_err());
        assert!(picture(Path::new("a.png")).is_err());
        assert!(picture(&root.join("missing.png")).is_err());
    }

    #[test]
    fn backups_come_back() {
        let data = Temporary::new("backups");
        let backups = Backups::new(&data);
        let unsaved = ("text".to_owned(), Some("s".to_owned()));
        assert_eq!(backups.get("p", "a.txt"), None);
        backups.set("p", "a.txt", Some(unsaved.clone())).unwrap();
        assert_eq!(backups.get("p", "A.txt"), Some(unsaved));
        assert_eq!(backups.get("q", "a.txt"), None);
        backups.set("p", "a.txt", None).unwrap();
        backups.set("p", "a.txt", None).unwrap();
        assert_eq!(backups.get("p", "a.txt"), None);
    }
}
