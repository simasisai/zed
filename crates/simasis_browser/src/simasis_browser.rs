//! A browser tab: web pages and local dev servers, next to the code.

mod address;
#[cfg(target_os = "macos")]
mod web_view;

use gpui::{App, actions};
use workspace::Workspace;

actions!(
    browser,
    [
        /// Goes to the previous page.
        Back,
        /// Goes to the next page.
        Forward,
        /// Reloads the page.
        Reload,
        /// Moves the cursor to the address bar.
        FocusAddress,
        /// Moves the cursor to the page.
        FocusPage,
        /// Opens what the address bar says.
        Go,
        /// Opens the page in the computer's default browser.
        OpenInDefaultBrowser,
    ]
);

pub fn init(cx: &mut App) {
    cx.observe_new(|workspace: &mut Workspace, _, _| {
        workspace.register_action(|workspace, _: &zed_actions::browser::Open, window, cx| {
            #[cfg(target_os = "macos")]
            view::BrowserView::open(None, workspace, window, cx);
            #[cfg(not(target_os = "macos"))]
            {
                let _ = (workspace, window);
                cx.open_url("https://www.google.com");
            }
        });
    })
    .detach();
}

#[cfg(target_os = "macos")]
mod view;
