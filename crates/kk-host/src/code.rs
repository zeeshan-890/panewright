//! Language servers of projects.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use crate::host::Host;

impl Host {
    /// Keeps the list of language servers that windows see up to date.
    pub async fn show_languages(self: Arc<Self>) {
        loop {
            self.languages.changed.notified().await;
            let languages = self.languages.list();
            self.board.update(|state| state.languages = languages);
            // Servers tell about their progress often while they start.
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    pub fn sync_text(&self, project: &str, path: &str, text: String) -> Result<Value, String> {
        let project = self.project(project)?;
        // A server runs code of the project, such as build scripts.
        if project.trusted && !project.no_languages {
            let folder = Path::new(&project.folder);
            kk_files::resolve(folder, path).map_err(|error| error.to_string())?;
            self.languages.sync(&project.id, folder, path, text);
        }
        Ok(Value::Null)
    }
}
