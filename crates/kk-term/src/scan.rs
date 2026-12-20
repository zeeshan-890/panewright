//! Reads along with a terminal's output to learn its title, the address of a development server,
//! and which modes are on. It never changes the output.

/// Longest title or line that is looked at.
const MAX_TEXT: usize = 512;
const MAX_PARAMETERS: usize = 64;

/// Modes that change what a screen looks like or what keys send. A replay that starts in the
/// middle must begin with them.
const MODES: [u16; 11] = [1, 25, 47, 1000, 1002, 1003, 1004, 1006, 1047, 1049, 2004];
/// The only one that is on from the start.
const CURSOR: u16 = 25;

#[derive(Debug, Default, Clone, Copy, PartialEq)]
enum At {
    #[default]
    Text,
    Escape,
    Control,
    /// A command that ends with a bell or `ESC \`. `true` after its `ESC`.
    Command(bool),
}

#[derive(Debug, Default)]
pub struct Scanner {
    at: At,
    /// What is being collected: the parameters or the command.
    part: Vec<u8>,
    line: Vec<u8>,
    /// Modes that differ from how a terminal starts.
    changed: Vec<u16>,
    pub title: Option<String>,
    pub address: Option<String>,
}

impl Scanner {
    /// Returns whether the title or the address changed.
    pub fn read(&mut self, bytes: &[u8]) -> bool {
        let before = (self.title.clone(), self.address.clone());
        for byte in bytes {
            self.step(*byte);
        }
        self.look_for_address();
        before != (self.title.clone(), self.address.clone())
    }

    /// Text that puts a fresh terminal into the modes this one is in.
    pub fn modes(&self) -> String {
        let set = |mode: &u16| format!("\x1b[?{mode}{}", if *mode == CURSOR { 'l' } else { 'h' });
        self.changed.iter().map(set).collect()
    }

    fn step(&mut self, byte: u8) {
        self.at = match (self.at, byte) {
            (At::Command(true), b'\\') | (At::Command(_), 7) => {
                self.command();
                At::Text
            }
            (At::Command(_), 0x1b) => At::Command(true),
            (At::Command(_), _) => {
                if self.part.len() < MAX_TEXT {
                    self.part.push(byte);
                }
                At::Command(false)
            }
            (_, 0x1b) => At::Escape,
            (At::Escape, b'[') => {
                self.part.clear();
                At::Control
            }
            // Commands, and the older kinds of text that end the same way.
            (At::Escape, b']' | b'P' | b'^' | b'_') => {
                self.part.clear();
                self.part.push(byte);
                At::Command(false)
            }
            (At::Escape, _) => At::Text,
            (At::Control, 0x40..=0x7e) => {
                self.control(byte);
                At::Text
            }
            (At::Control, _) => {
                if self.part.len() < MAX_PARAMETERS {
                    self.part.push(byte);
                }
                At::Control
            }
            (At::Text, b'\r' | b'\n') => {
                self.look_for_address();
                self.line.clear();
                At::Text
            }
            (At::Text, _) => {
                if self.line.len() >= MAX_TEXT {
                    self.look_for_address();
                    self.line.clear();
                }
                self.line.push(byte);
                At::Text
            }
        };
    }

    fn control(&mut self, last: u8) {
        let Some((b'?', list)) = self.part.split_first() else { return };
        if !matches!(last, b'h' | b'l') {
            return;
        }
        for mode in list.split(|byte| *byte == b';') {
            let mode = std::str::from_utf8(mode).ok().and_then(|mode| mode.parse().ok());
            let Some(mode) = mode.filter(|mode| MODES.contains(mode)) else { continue };
            self.changed.retain(|other| *other != mode);
            if (last == b'h') != (mode == CURSOR) {
                self.changed.push(mode);
            }
        }
    }

    fn command(&mut self) {
        let text = String::from_utf8_lossy(&self.part);
        let title = text.strip_prefix("]0;").or_else(|| text.strip_prefix("]2;"));
        let Some(title) = title else { return };
        let title: String = title.chars().filter(|c| !c.is_control()).take(100).collect();
        // Shells start by naming their own program or folder, which says nothing.
        let empty = title.trim().is_empty()
            || title.trim_end().to_lowercase().ends_with(".exe")
            || title.starts_with("MINGW64:");
        self.title = (!empty).then(|| title.trim().to_owned());
    }

    fn look_for_address(&mut self) {
        if self.address.is_none() && self.line.contains(&b':') {
            self.address = find_address(&String::from_utf8_lossy(&self.line));
        }
    }
}

/// The address of a server on this PC, such as `http://localhost:5173`.
fn find_address(text: &str) -> Option<String> {
    for (at, _) in text.match_indices("://") {
        let (before, rest) = (text.get(..at)?, text.get(at + 3..)?);
        let scheme = if before.ends_with("https") { "https" } else { "http" };
        if !before.ends_with(scheme) {
            continue;
        }
        let hosts = ["localhost", "127.0.0.1", "0.0.0.0", "[::1]", "[::]"];
        let Some(rest) = hosts.iter().find_map(|host| rest.strip_prefix(host)) else { continue };
        let Some(rest) = rest.strip_prefix(':') else { continue };
        let port: String = rest.chars().take_while(char::is_ascii_digit).take(6).collect();
        // A number at the very end may still be arriving.
        let complete = rest.len() > port.len() || port.len() >= 4;
        if complete && port.parse::<u16>().is_ok_and(|port| port > 0) {
            return Some(format!("{scheme}://localhost:{port}"));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_titles_and_servers_across_pieces() {
        let mut scanner = Scanner::default();
        assert!(!scanner.read(b"\x1b]0;C:\\WINDOWS\\system32\\cmd.exe\x07"));
        assert!(!scanner.read(b"\x1b]2;npm "));
        assert!(scanner.read(b"run dev\x1b\\"));
        assert_eq!(scanner.title.as_deref(), Some("npm run dev"));
        assert!(!scanner.read(b"  Local: \x1b[36mhttp://localhost:\x1b[1m"));
        assert!(scanner.read(b"5173\x1b[22m/\x1b[39m\r\n"));
        assert_eq!(scanner.address.as_deref(), Some("http://localhost:5173"));
    }

    #[test]
    fn ignores_addresses_elsewhere() {
        for text in ["https://example.com:80/", "http://localhost/", "ftp://localhost:21 "] {
            assert_eq!(find_address(text), None, "{text}");
        }
        assert_eq!(find_address("at https://0.0.0.0:80 "), Some("https://localhost:80".into()));
    }

    #[test]
    fn remembers_modes() {
        let mut scanner = Scanner::default();
        scanner.read(b"\x1b[?1049h\x1b[?25l\x1b[?1006;2004h\x1b[?2004l\x1b[31m");
        assert_eq!(scanner.modes(), "\x1b[?1049h\x1b[?25l\x1b[?1006h");
        scanner.read(b"\x1b[?1049l\x1b[?25h\x1b[?1006l");
        assert_eq!(scanner.modes(), "");
    }
}
