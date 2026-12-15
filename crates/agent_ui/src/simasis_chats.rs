//! Keeps the sidebar's Simasis chats the same as Simasis's own list: one started in Simasis
//! Desktop shows up here by itself, with its title, moves up when it goes on there, and leaves
//! when it is deleted there.

use std::{
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

use acp_thread::{AgentSessionInfo, AgentSessionList, AgentSessionListRequest};
use agent::ThreadStore;
use agent_client_protocol::v2::schema as acp;
use chrono::{DateTime, TimeDelta, Utc};
use collections::HashSet;
use fs::Fs;
use gpui::{App, AsyncApp, Entity, Task, WeakEntity};
use project::{Project, agent_server_store::simasis_program};

use crate::{
    Agent,
    agent_connection_store::AgentConnectionStore,
    thread_metadata_store::{ThreadId, ThreadMetadata, ThreadMetadataStore, WorktreePaths},
};

const INTERVAL: Duration = Duration::from_secs(5);
/// A chat used this recently may not be in Simasis's list yet.
const SETTLED: TimeDelta = TimeDelta::minutes(1);

pub(crate) fn keep_listed(
    project: WeakEntity<Project>,
    connections: WeakEntity<AgentConnectionStore>,
    cx: &mut App,
) -> Task<()> {
    if !simasis_program().is_some_and(|program| program.is_file()) {
        return Task::ready(());
    }
    cx.spawn(async move |cx| {
        // Every chat the first time a folder is seen; after that the newest are enough.
        let mut seen = HashSet::default();
        loop {
            let Some(folders) = project
                .upgrade()
                .map(|project| cx.update(|cx| open_folders(&project, cx)))
            else {
                return;
            };
            for folder in folders {
                let Some(connections) = connections.upgrade() else {
                    return;
                };
                // Simasis may not be running yet; the next round finds out.
                match refresh(&connections, &folder, !seen.contains(&folder), cx).await {
                    Ok(()) => {
                        seen.insert(folder);
                    }
                    Err(error) => log::debug!("Simasis chats not listed: {error:#}"),
                }
            }
            cx.background_executor().timer(INTERVAL).await;
        }
    })
}

fn open_folders(project: &Entity<Project>, cx: &App) -> Vec<PathBuf> {
    let project = project.read(cx);
    if !project.is_local() {
        return Vec::new();
    }
    project
        .visible_worktrees(cx)
        .filter(|worktree| !worktree.read(cx).is_single_file())
        .map(|worktree| worktree.read(cx).abs_path().to_path_buf())
        .collect()
}

async fn refresh(
    connections: &Entity<AgentConnectionStore>,
    folder: &PathBuf,
    all: bool,
    cx: &mut AsyncApp,
) -> anyhow::Result<()> {
    let connected = cx.update(|cx| {
        let agent = Agent::simasis();
        let server = agent.server(<dyn Fs>::global(cx), ThreadStore::global(cx));
        let entry = connections.update(cx, |connections, cx| {
            connections.request_connection(agent, server, cx)
        });
        entry.read(cx).wait_for_connection()
    });
    let connection = connected.await?.connection;
    let Some(list) = cx.update(|cx| connection.session_list(cx)) else {
        return Ok(());
    };
    let asked_at = Utc::now();
    let newest = page(&list, folder, None, cx).await?;
    let mut listed = ids(&newest.sessions);
    let mut complete = newest.next_cursor.is_none();
    let more = newest.next_cursor.filter(|_| all);
    cx.update(|cx| merge(newest.sessions, false, cx));
    if let Some(cursor) = more {
        // The older ones are in the history, not in the sidebar.
        let older = page(&list, folder, Some(cursor), cx).await?;
        listed.extend(ids(&older.sessions));
        complete = older.next_cursor.is_none();
        cx.update(|cx| merge(older.sessions, true, cx));
    }
    if complete {
        cx.update(|cx| forget_deleted(folder, &listed, asked_at - SETTLED, cx));
    }
    Ok(())
}

async fn page(
    list: &Rc<dyn AgentSessionList>,
    folder: &PathBuf,
    cursor: Option<String>,
    cx: &mut AsyncApp,
) -> anyhow::Result<acp_thread::AgentSessionListResponse> {
    let request = AgentSessionListRequest {
        cwd: Some(folder.clone()),
        cursor,
        ..Default::default()
    };
    cx.update(|cx| list.list_sessions(request, cx)).await
}

fn ids(sessions: &[AgentSessionInfo]) -> HashSet<acp::SessionId> {
    sessions.iter().map(|s| s.session_id.clone()).collect()
}

/// Drops the chats that Simasis no longer has. `listed` is every chat it has in this folder.
fn forget_deleted(
    folder: &Path,
    listed: &HashSet<acp::SessionId>,
    before: DateTime<Utc>,
    cx: &mut App,
) {
    // Also what Simasis answers while its own storage is not ready.
    if listed.is_empty() {
        return;
    }
    let store = ThreadMetadataStore::global(cx);
    let agent = Agent::simasis().id();
    let gone = store
        .read(cx)
        .entries()
        .filter(|known| {
            known.agent_id == agent
                && known.remote_connection.is_none()
                && known.title.is_some()
                && known.updated_at < before
                && matches!(known.folder_paths().paths(), [only] if only == folder)
                && known
                    .session_id
                    .as_ref()
                    .is_some_and(|id| !listed.contains(id))
        })
        .map(|known| known.thread_id)
        .collect::<Vec<_>>();
    store.update(cx, |store, cx| {
        for thread in gone {
            store.delete(thread, cx);
        }
    });
}

fn merge(sessions: Vec<AgentSessionInfo>, archived: bool, cx: &mut App) {
    let store = ThreadMetadataStore::global(cx);
    if !store.read(cx).is_loaded() {
        return;
    }
    let changed = sessions
        .into_iter()
        .filter_map(|session| {
            let Some(known) = store.read(cx).entry_by_session(&session.session_id) else {
                let updated_at = session.updated_at.unwrap_or_else(Utc::now);
                return Some(ThreadMetadata {
                    thread_id: ThreadId::new(),
                    session_id: Some(session.session_id),
                    agent_id: Agent::simasis().id(),
                    title: session.title,
                    title_override: None,
                    updated_at,
                    created_at: session.created_at,
                    interacted_at: Some(updated_at),
                    worktree_paths: WorktreePaths::from_folder_paths(&session.work_dirs?),
                    remote_connection: None,
                    archived,
                });
            };
            let went_on = session.updated_at.filter(|at| *at > known.updated_at);
            let title = session.title.or_else(|| known.title.clone());
            (went_on.is_some() || title != known.title).then(|| ThreadMetadata {
                title,
                updated_at: went_on.unwrap_or(known.updated_at),
                interacted_at: went_on.or(known.interacted_at),
                // Archived here, then continued in Simasis Desktop: it is in use again.
                archived: known.archived && (archived || went_on.is_none()),
                ..known.clone()
            })
        })
        .collect::<Vec<_>>();
    if !changed.is_empty() {
        store.update(cx, |store, cx| store.save_all(changed, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use workspace::PathList;

    fn chat(id: &str, title: &str, at: DateTime<Utc>) -> AgentSessionInfo {
        AgentSessionInfo {
            session_id: acp::SessionId::new(id),
            title: Some(title.to_string().into()),
            work_dirs: Some(PathList::new(&[Path::new("/project")])),
            updated_at: Some(at),
            created_at: None,
            meta: None,
        }
    }

    #[gpui::test]
    async fn test_chats_follow_simasis(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let settings = settings::SettingsStore::test(cx);
            cx.set_global(settings);
            ThreadMetadataStore::init_global(cx);
        });
        cx.run_until_parked();
        let shown = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let paths = PathList::new(&[Path::new("/project")]);
                let store = ThreadMetadataStore::global(cx).read(cx);
                let mut shown = store
                    .entries_for_path(&paths, None)
                    .map(|thread| thread.display_title().to_string())
                    .collect::<Vec<_>>();
                shown.sort();
                shown
            })
        };
        let start = Utc::now();
        let later = start + TimeDelta::minutes(5);

        cx.update(|cx| {
            merge(
                vec![chat("a", "One", start), chat("b", "Two", start)],
                false,
                cx,
            )
        });
        cx.update(|cx| merge(vec![chat("old", "Old", start)], true, cx));
        assert_eq!(shown(cx), ["One", "Two"]);

        // The same list again adds nothing; a new title is taken over, unless it was renamed here.
        cx.update(|cx| {
            let store = ThreadMetadataStore::global(cx);
            let renamed = store
                .read(cx)
                .entry_by_session(&acp::SessionId::new("b"))
                .unwrap()
                .thread_id;
            store.update(cx, |store, cx| {
                store.set_title_override(renamed, "Mine".into(), cx)
            });
            merge(
                vec![chat("a", "First", start), chat("b", "Second", start)],
                false,
                cx,
            );
        });
        assert_eq!(shown(cx), ["First", "Mine"]);

        // Archived here it stays away, until it goes on in Simasis.
        cx.update(|cx| {
            let store = ThreadMetadataStore::global(cx);
            let first = store
                .read(cx)
                .entry_by_session(&acp::SessionId::new("a"))
                .unwrap()
                .thread_id;
            store.update(cx, |store, cx| store.archive(first, None, cx));
            merge(vec![chat("a", "First", start)], false, cx);
        });
        assert_eq!(shown(cx), ["Mine"]);
        cx.update(|cx| merge(vec![chat("a", "First", later)], false, cx));
        assert_eq!(shown(cx), ["First", "Mine"]);

        // Deleted in Simasis it leaves, but not on an empty answer, from another folder's list,
        // or while it is too new to be listed.
        let mut forget = |folder: &str, ids: &[&str], before| {
            let listed = ids.iter().map(|id| acp::SessionId::new(*id)).collect();
            cx.update(|cx| forget_deleted(Path::new(folder), &listed, before, cx));
            shown(cx)
        };
        let after = later + TimeDelta::minutes(1);
        assert_eq!(forget("/project", &[], after), ["First", "Mine"]);
        assert_eq!(forget("/other", &["x"], after), ["First", "Mine"]);
        assert_eq!(forget("/project", &["b"], later), ["First", "Mine"]);
        assert_eq!(forget("/project", &["b"], after), ["Mine"]);
    }
}
