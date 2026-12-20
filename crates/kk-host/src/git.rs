//! Version control of projects, through the user's own Git.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use kk_git::{GitError, Repository};
use kk_ipc::{GitAct, GitCompare, PullRequests};
use serde_json::Value;
use tokio::sync::Mutex as AsyncMutex;

use crate::host::{Host, reply};

/// Changes to one project's repository happen one after the other.
#[derive(Default)]
pub struct Turns(Mutex<HashMap<String, Arc<AsyncMutex<()>>>>);

impl Turns {
    fn of(&self, project: &str) -> Arc<AsyncMutex<()>> {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // Those nobody holds are not needed any more.
        all.retain(|_, turn| Arc::strong_count(turn) > 1);
        all.entry(project.to_owned()).or_default().clone()
    }
}

fn said(error: GitError) -> String {
    error.to_string()
}

impl Host {
    /// A folder that Git may work in. A repository can name programs that Git starts, so an
    /// unknown one is not touched.
    fn git_folder(&self, project: &str) -> Result<String, String> {
        let project = self.project(project)?;
        if project.trusted { Ok(project.folder) } else { Err("Trust this folder first.".into()) }
    }

    async fn repository(&self, project: &str) -> Result<Repository, String> {
        let folder = self.git_folder(project)?;
        Repository::find(Path::new(&folder)).await.map_err(said)
    }

    pub async fn git_status(&self, project: &str) -> Result<Value, String> {
        let folder = self.git_folder(project)?;
        match Repository::find(Path::new(&folder)).await {
            Err(GitError::NoRepository) => Ok(Value::Null),
            Err(error) => Err(said(error)),
            Ok(place) => reply(kk_git::status(&place).await.map_err(said)?),
        }
    }

    pub async fn git_compare(
        &self,
        project: &str,
        path: &str,
        from: Option<String>,
        compare: GitCompare,
    ) -> Result<Value, String> {
        let place = self.repository(project).await?;
        reply(kk_git::compare(&place, path, from.as_deref(), &compare).await.map_err(said)?)
    }

    pub async fn git_history(
        &self,
        project: &str,
        skip: u32,
        path: Option<String>,
    ) -> Result<Value, String> {
        let place = self.repository(project).await?;
        reply(kk_git::history(&place, skip, path.as_deref()).await.map_err(said)?)
    }

    pub async fn git_details(&self, project: &str, id: &str) -> Result<Value, String> {
        reply(kk_git::details(&self.repository(project).await?, id).await.map_err(said)?)
    }

    pub async fn git_branches(&self, project: &str) -> Result<Value, String> {
        reply(kk_git::branches(&self.repository(project).await?).await.map_err(said)?)
    }

    pub async fn git_stashes(&self, project: &str) -> Result<Value, String> {
        reply(kk_git::stashes(&self.repository(project).await?).await.map_err(said)?)
    }

    pub async fn pull_requests(&self, project: &str) -> Result<Value, String> {
        let found: PullRequests = kk_git::pull_requests(&self.repository(project).await?).await;
        reply(found)
    }

    pub async fn git(&self, project: &str, act: GitAct) -> Result<Value, String> {
        let turn = self.turns.of(project);
        let _turn = turn.lock().await;
        if act == GitAct::Init {
            let folder = self.git_folder(project)?;
            kk_git::init(Path::new(&folder)).await.map_err(said)?;
            return Ok(Value::Null);
        }
        let place = self.repository(project).await?;
        reply(kk_git::act(&place, act).await.map_err(said)?)
    }

    pub async fn make_worktree(&self, project: &str, name: &str) -> Result<PathBuf, String> {
        let turn = self.turns.of(project);
        let _turn = turn.lock().await;
        let place = self.repository(project).await?;
        kk_git::add_worktree(&place, name).await.map_err(said)
    }

    pub async fn delete_worktree(&self, project: &str, folder: &Path) -> Result<(), String> {
        let turn = self.turns.of(project);
        let _turn = turn.lock().await;
        let place = self.repository(project).await?;
        kk_git::remove_worktree(&place, folder).await.map_err(said)
    }

    pub async fn suggest_message(&self, project: &str) -> Result<Value, String> {
        let place = self.repository(project).await?;
        let change = kk_git::to_commit(&place).await.map_err(said)?;
        let program = self.cli().await?.path;
        reply(kk_claude::tool::suggest_message(&program, &place.root, &change).await?)
    }
}
