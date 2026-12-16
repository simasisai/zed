//! A remote folder reached through a program on this computer. The program carries the bytes
//! between its stdio and `zed-remote-server proxy` on the other side, however it gets there, so
//! whoever provides it also decides where the server runs and who may reach it.
//!
//! Only files and what the server does by itself (search, git) work this way. Nothing can be
//! started on the remote from here: no terminals, no port forwarding, no uploads.

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use anyhow::{Context as _, Result, anyhow};
use async_trait::async_trait;
use collections::HashMap;
use futures::channel::mpsc::{Sender, UnboundedReceiver, UnboundedSender};
use gpui::{App, AsyncApp, Task};
use rpc::proto::Envelope;
use util::{
    command::Stdio,
    paths::{PathStyle, RemotePathBuf},
};

use crate::{
    RemoteArch, RemoteClientDelegate, RemoteConnection, RemoteConnectionOptions, RemoteOs,
    RemotePlatform,
    remote_client::{CommandTemplate, Interactive},
};

#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct CommandConnectionOptions {
    /// What the user sees.
    pub name: String,
    pub program: PathBuf,
    /// Names the remote to the program. Added to it: `check`, which fails with what to tell the
    /// user when the remote cannot be opened, then `proxy --identifier <id> [--reconnect]`.
    pub args: Vec<String>,
}

pub(crate) struct CommandConnection {
    options: CommandConnectionOptions,
    killed: AtomicBool,
}

impl CommandConnection {
    pub(crate) async fn new(
        options: CommandConnectionOptions,
        delegate: Arc<dyn RemoteClientDelegate>,
        cx: &mut AsyncApp,
    ) -> Result<Self> {
        delegate.set_status(Some("Connecting"), cx);
        let output = util::command::new_command(&options.program)
            .args(&options.args)
            .arg("check")
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .output()
            .await
            .with_context(|| format!("failed to start {}", options.program.display()))?;
        if !output.status.success() {
            let message = String::from_utf8_lossy(&output.stderr);
            let message = message.trim();
            anyhow::bail!(if message.is_empty() {
                format!("{} could not be reached", options.name)
            } else {
                message.to_owned()
            });
        }
        Ok(Self {
            options,
            killed: AtomicBool::new(false),
        })
    }

    fn proxy_args(&self, unique_identifier: String, reconnect: bool) -> Vec<String> {
        let mut args = self.options.args.clone();
        args.extend(["proxy".into(), "--identifier".into(), unique_identifier]);
        if reconnect {
            args.push("--reconnect".into());
        }
        args
    }
}

#[async_trait(?Send)]
impl RemoteConnection for CommandConnection {
    fn start_proxy(
        &self,
        unique_identifier: String,
        reconnect: bool,
        incoming_tx: UnboundedSender<Envelope>,
        outgoing_rx: UnboundedReceiver<Envelope>,
        connection_activity_tx: Sender<()>,
        _delegate: Arc<dyn RemoteClientDelegate>,
        cx: &mut AsyncApp,
    ) -> Task<Result<i32>> {
        let child = util::command::new_command(&self.options.program)
            .args(self.proxy_args(unique_identifier, reconnect))
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("failed to start {}", self.options.program.display()));
        match child {
            // The exit code goes to the caller as it is: one of them means that the server is gone.
            Ok(child) => super::handle_rpc_messages_over_child_process_stdio(
                child,
                incoming_tx,
                outgoing_rx,
                connection_activity_tx,
                cx,
            ),
            Err(error) => Task::ready(Err(error)),
        }
    }

    fn upload_directory(&self, _: PathBuf, _: RemotePathBuf, _: &App) -> Task<Result<()>> {
        Task::ready(Err(anyhow!("this connection does not take uploads")))
    }

    async fn kill(&self) -> Result<()> {
        // The proxy goes with the task that holds it.
        self.killed.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn has_been_killed(&self) -> bool {
        self.killed.load(Ordering::SeqCst)
    }

    fn build_command(
        &self,
        _program: Option<String>,
        _args: &[String],
        _env: &HashMap<String, String>,
        _working_dir: Option<String>,
        _port_forward: Option<(u16, String, u16)>,
        _interactive: Interactive,
    ) -> Result<CommandTemplate> {
        Err(anyhow!(
            "{} has no terminal: only its files can be opened here",
            self.options.name
        ))
    }

    fn build_forward_ports_command(
        &self,
        _forwards: Vec<(u16, String, u16)>,
    ) -> Result<CommandTemplate> {
        Err(anyhow!("this connection does not forward ports"))
    }

    fn connection_options(&self) -> RemoteConnectionOptions {
        RemoteConnectionOptions::Command(self.options.clone())
    }

    fn path_style(&self) -> PathStyle {
        PathStyle::Unix
    }

    fn remote_platform(&self) -> RemotePlatform {
        RemotePlatform {
            os: RemoteOs::Linux,
            arch: RemoteArch::X86_64,
        }
    }

    fn remote_os_version(&self) -> Option<String> {
        None
    }

    fn shell(&self) -> String {
        self.default_system_shell()
    }

    fn default_system_shell(&self) -> String {
        "/bin/sh".into()
    }

    fn has_wsl_interop(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_is_told_which_server_to_reach() {
        let connection = CommandConnection {
            options: CommandConnectionOptions {
                name: "Example".into(),
                program: "/bin/example".into(),
                args: vec!["remote".into(), "folder-1".into()],
            },
            killed: AtomicBool::new(false),
        };
        assert_eq!(
            connection.proxy_args("workspace-1".into(), false),
            ["remote", "folder-1", "proxy", "--identifier", "workspace-1"]
        );
        assert_eq!(
            connection
                .proxy_args("workspace-1".into(), true)
                .last()
                .map(String::as_str),
            Some("--reconnect")
        );
    }
}
