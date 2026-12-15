//! The button that switches to Simasis Desktop, the app this editor belongs to. It is on screen in
//! every window: in the title bar, or in the status bar when the title bar is hidden.

use gpui::{ClickEvent, MouseButton, Role, WeakEntity, img};
use platform_title_bar::TitleBarSettings;
use project::agent_server_store::simasis_program;
use std::path::PathBuf;
use ui::{Tooltip, prelude::*};
use util::{ResultExt as _, command::new_command};
use workspace::{
    HideStatusItem, ItemHandle, StatusItemView, Toast, Workspace, notifications::NotificationId,
};
use zed_actions::simasis::OpenSimasisDesktop;

/// In a title bar narrower than this the button is the logo and the arrow, without the name.
const ROOM_FOR_NAME: Pixels = px(480.);

pub(crate) fn init(cx: &mut App) {
    // With no window open, from the menu bar.
    cx.on_action(|_: &OpenSimasisDesktop, cx| {
        cx.spawn(async move |_| open(None).await.log_err()).detach();
    });
}

pub(crate) fn register(workspace: &mut Workspace) {
    workspace.register_action(|workspace, _: &OpenSimasisDesktop, _, cx| switch(workspace, cx));
}

fn switch(workspace: &mut Workspace, cx: &mut Context<Workspace>) {
    let project = workspace.project().read(cx);
    let folder = project
        .is_local()
        .then(|| project.active_project_directory(cx))
        .flatten()
        .map(|folder| folder.to_path_buf());
    cx.spawn(async move |workspace, cx| {
        if let Err(problem) = open(folder).await {
            struct SimasisDesktopProblem;
            workspace
                .update(cx, |workspace, cx| {
                    let id = NotificationId::unique::<SimasisDesktopProblem>();
                    workspace.show_toast(Toast::new(id, problem.to_string()).autohide(), cx);
                })
                .log_err();
        }
    })
    .detach();
}

/// The Simasis program knows how to reach the app, and what to do when it isn't running.
async fn open(folder: Option<PathBuf>) -> anyhow::Result<()> {
    let program = simasis_program()
        .filter(|program| program.is_file())
        .ok_or_else(|| anyhow::anyhow!("This build can't open Simasis Desktop."))?;
    let output = new_command(program)
        .arg("open-desktop")
        .args(folder)
        .output()
        .await?;
    anyhow::ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}

pub(crate) fn button(
    workspace: WeakEntity<Workspace>,
    window: &Window,
    cx: &App,
) -> impl IntoElement + use<> {
    let sidebar = workspace
        .upgrade()
        .and_then(|workspace| workspace.read(cx).multi_workspace()?.upgrade())
        .map_or(px(0.), |windows| {
            windows.read(cx).shown_sidebar_width(window, cx)
        });
    let room = window.viewport_size().width - sidebar;
    let colors = cx.theme().colors();
    let (hover, active, focused) = (
        colors.element_hover,
        colors.element_active,
        colors.border_focused,
    );
    h_flex()
        .id("simasis-desktop")
        .debug_selector(|| "SIMASIS-DESKTOP".into())
        .role(Role::Button)
        .aria_label("Simasis Desktop")
        .tab_index(0)
        .flex_none()
        .h(rems_from_px(22_f32))
        .px_2()
        .gap_1()
        .rounded_full()
        .border_1()
        .border_color(colors.border)
        .bg(colors.element_background)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .active(move |style| style.bg(active))
        .focus_visible(move |style| style.border_color(focused))
        .child(img("images/simasis_mark.svg").size(rems_from_px(14_f32)))
        .when(room >= ROOM_FOR_NAME, |this| {
            this.child(Label::new("Simasis Desktop").size(LabelSize::Small))
        })
        .child(
            Icon::new(IconName::ArrowUpRight)
                .size(IconSize::XSmall)
                .color(Color::Muted),
        )
        .tooltip(|_, cx| Tooltip::for_action("Switch to Simasis Desktop", &OpenSimasisDesktop, cx))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_: &ClickEvent, _, cx| {
            workspace.update(cx, switch).log_err();
        })
}

/// Stands in for the title bar's button while that bar is hidden.
pub struct SimasisDesktopStatus {
    workspace: WeakEntity<Workspace>,
}

impl SimasisDesktopStatus {
    pub fn new(workspace: &Workspace) -> Self {
        Self {
            workspace: workspace.weak_handle(),
        }
    }
}

impl Render for SimasisDesktopStatus {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().when(
            !TitleBarSettings::is_title_bar_visible(window, cx),
            |this| this.child(button(self.workspace.clone(), window, cx)),
        )
    }
}

impl StatusItemView for SimasisDesktopStatus {
    fn set_active_pane_item(
        &mut self,
        _: Option<&dyn ItemHandle>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
    }

    /// Shown only where the title bar's own setting hides it.
    fn hide_setting(&self, _: &App) -> Option<HideStatusItem> {
        None
    }
}
