use std::time::Duration;

use editor::Editor;
use futures::{StreamExt as _, channel::mpsc};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Render, SharedString,
    Task, WeakEntity, Window,
};
use ui::{Tooltip, prelude::*};
use workspace::{
    Workspace,
    item::{Item, ItemEvent, TabContentParams},
};

use crate::{
    Back, FocusAddress, FocusPage, Forward, Go, OpenInDefaultBrowser, Reload, address,
    web_view::{PageEvent, PageState, WebView},
};

/// How often the address, title and buttons are brought up to date. Pages also change their
/// address without a navigation, so there is no single event to wait for.
const REFRESH: Duration = Duration::from_millis(300);

pub struct BrowserView {
    address: Entity<Editor>,
    web_view: Result<WebView, SharedString>,
    page: PageState,
    /// Where the tab was last sent, shown until the page itself has an address.
    requested: Option<String>,
    error: Option<SharedString>,
    focus_handle: FocusHandle,
    workspace: WeakEntity<Workspace>,
    _events: Task<()>,
    _refresh: Task<()>,
}

impl BrowserView {
    pub fn open(
        url: Option<String>,
        workspace: &mut Workspace,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        let handle = workspace.weak_handle();
        let view = cx.new(|cx| Self::new(url, handle, window, cx));
        workspace.add_item_to_active_pane(Box::new(view), None, true, window, cx);
    }

    fn new(
        url: Option<String>,
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (sender, mut events) = mpsc::unbounded();
        let web_view = WebView::new(sender, window, cx)
            .map_err(|error| SharedString::from(format!("The browser can't start: {error}")));
        let address = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_placeholder_text(
                "Search, or enter an address such as localhost:3000",
                window,
                cx,
            );
            editor
        });

        let events = cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = events.next().await {
                let handled = this.update_in(cx, |this, window, cx| match event {
                    PageEvent::Started => {
                        this.error = None;
                        cx.notify();
                    }
                    PageEvent::Failed(message) => {
                        this.error = Some(message.into());
                        cx.notify();
                    }
                    PageEvent::NewTab(url) => {
                        let workspace = this.workspace.clone();
                        window.defer(cx, move |window, cx| {
                            workspace
                                .update(cx, |workspace, cx| {
                                    Self::open(Some(url), workspace, window, cx);
                                })
                                .ok();
                        });
                    }
                });
                if handled.is_err() {
                    break;
                }
            }
        });
        let refresh = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(REFRESH).await;
                if this
                    .update_in(cx, |this, window, cx| this.refresh(window, cx))
                    .is_err()
                {
                    break;
                }
            }
        });

        let mut this = Self {
            address,
            web_view,
            page: PageState::default(),
            requested: None,
            error: None,
            focus_handle: cx.focus_handle(),
            workspace,
            _events: events,
            _refresh: refresh,
        };
        if let Some(url) = url {
            this.load(url, window, cx);
        }
        this
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(web_view) = &self.web_view else {
            return;
        };
        let page = web_view.state();
        if page == self.page {
            return;
        }
        let moved = page.url != self.page.url && !page.url.is_empty();
        self.page = page;
        // Never replace what someone is typing.
        if moved && !self.address.focus_handle(cx).is_focused(window) {
            self.show_address(window, cx);
        }
        cx.emit(ItemEvent::UpdateTab);
        cx.notify();
    }

    fn current_url(&self) -> Option<String> {
        (!self.page.url.is_empty())
            .then(|| self.page.url.clone())
            .or_else(|| self.requested.clone())
    }

    fn show_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.current_url().unwrap_or_default();
        self.address
            .update(cx, |address, cx| address.set_text(url, window, cx));
    }

    fn load(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Ok(web_view) = &self.web_view {
            web_view.load(&url);
            self.error = None;
            self.address
                .update(cx, |address, cx| address.set_text(url.clone(), window, cx));
            self.requested = Some(url);
            self.focus_page(window, cx);
            cx.notify();
        }
    }

    fn focus_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Ok(web_view) = &self.web_view {
            web_view.element.focus_handle(cx).focus(window, cx);
        }
    }

    fn go(&mut self, _: &Go, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(url) = address::resolve(&self.address.read(cx).text(cx)) {
            self.load(url, window, cx);
        }
    }

    fn focus_address(&mut self, _: &FocusAddress, window: &mut Window, cx: &mut Context<Self>) {
        self.address.update(cx, |address, cx| {
            address.select_all(&editor::actions::SelectAll, window, cx);
            address.focus_handle(cx).focus(window, cx);
        });
    }

    fn reload(&mut self, _: &Reload, window: &mut Window, cx: &mut Context<Self>) {
        // A page that never opened has nothing to reload: ask for its address again.
        if self.error.is_some()
            && let Some(url) = self.requested.clone().or_else(|| self.current_url())
        {
            self.load(url, window, cx);
        } else if let Ok(web_view) = &self.web_view {
            web_view.reload();
        }
    }

    fn back(&mut self, _: &Back, _: &mut Window, cx: &mut Context<Self>) {
        if let Ok(web_view) = &self.web_view {
            self.error = None;
            web_view.back();
            cx.notify();
        }
    }

    fn forward(&mut self, _: &Forward, _: &mut Window, cx: &mut Context<Self>) {
        if let Ok(web_view) = &self.web_view {
            self.error = None;
            web_view.forward();
            cx.notify();
        }
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let has_page = self.current_url().is_some();
        h_flex()
            .flex_none()
            .w_full()
            .px_2()
            .py_1()
            .gap_1()
            .bg(cx.theme().colors().toolbar_background)
            .border_b_1()
            .border_color(cx.theme().colors().border_variant)
            .child(
                IconButton::new("back", IconName::ArrowLeft)
                    .icon_size(IconSize::Small)
                    .disabled(!self.page.can_go_back)
                    .tooltip(Tooltip::text("Back"))
                    .on_click(cx.listener(|this, _, window, cx| this.back(&Back, window, cx))),
            )
            .child(
                IconButton::new("forward", IconName::ArrowRight)
                    .icon_size(IconSize::Small)
                    .disabled(!self.page.can_go_forward)
                    .tooltip(Tooltip::text("Forward"))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.forward(&Forward, window, cx)),
                    ),
            )
            .child(if self.page.loading {
                IconButton::new("stop", IconName::Close)
                    .icon_size(IconSize::Small)
                    .tooltip(Tooltip::text("Stop"))
                    .on_click(cx.listener(|this, _, _, _| {
                        if let Ok(web_view) = &this.web_view {
                            web_view.stop();
                        }
                    }))
            } else {
                IconButton::new("reload", IconName::RotateCw)
                    .icon_size(IconSize::Small)
                    .disabled(!has_page)
                    .tooltip(Tooltip::text("Reload"))
                    .on_click(cx.listener(|this, _, window, cx| this.reload(&Reload, window, cx)))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().colors().border)
                    .bg(cx.theme().colors().editor_background)
                    .child(self.address.clone()),
            )
            .child(
                IconButton::new("open-outside", IconName::ArrowUpRight)
                    .icon_size(IconSize::Small)
                    .disabled(!has_page)
                    .tooltip(Tooltip::text("Open in your default browser"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(url) = this.current_url() {
                            cx.open_url(&url);
                        }
                    })),
            )
    }

    fn render_message(&self, message: SharedString, hint: SharedString) -> impl IntoElement {
        v_flex()
            .size_full()
            .justify_center()
            .items_center()
            .gap_1()
            .child(Label::new(message))
            .child(Label::new(hint).size(LabelSize::Small).color(Color::Muted))
    }
}

impl Render for BrowserView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match (&self.web_view, &self.error) {
            (Err(error), _) => self
                .render_message(error.clone(), SharedString::default())
                .into_any_element(),
            (Ok(_), Some(error)) => self
                .render_message("This page didn't open".into(), error.clone())
                .into_any_element(),
            (Ok(_), None) if self.current_url().is_none() => self
                .render_message(
                    "Open a page".into(),
                    "Type an address above, such as localhost:3000".into(),
                )
                .into_any_element(),
            (Ok(web_view), None) => web_view.element.clone().into_any_element(),
        };
        v_flex()
            .key_context("BrowserView")
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(cx.theme().colors().editor_background)
            .on_action(cx.listener(Self::go))
            .on_action(cx.listener(Self::back))
            .on_action(cx.listener(Self::forward))
            .on_action(cx.listener(Self::reload))
            .on_action(cx.listener(Self::focus_address))
            .on_action(cx.listener(|this, _: &FocusPage, window, cx| {
                this.show_address(window, cx);
                this.focus_page(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenInDefaultBrowser, _, cx| {
                if let Some(url) = this.current_url() {
                    cx.open_url(&url);
                }
            }))
            .child(self.render_toolbar(cx))
            .child(div().flex_1().min_h_0().w_full().child(body))
    }
}

impl Focusable for BrowserView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.web_view {
            Ok(web_view) if self.current_url().is_some() && self.error.is_none() => {
                web_view.element.focus_handle(cx)
            }
            _ => self.address.focus_handle(cx),
        }
    }
}

impl EventEmitter<ItemEvent> for BrowserView {}

impl Item for BrowserView {
    type Event = ItemEvent;

    fn to_item_events(event: &Self::Event, f: &mut dyn FnMut(ItemEvent)) {
        f(*event)
    }

    fn tab_icon(&self, _: &Window, _: &App) -> Option<Icon> {
        Some(Icon::new(IconName::ToolWeb))
    }

    fn tab_content(&self, params: TabContentParams, _: &Window, cx: &App) -> gpui::AnyElement {
        Label::new(self.tab_content_text(params.detail.unwrap_or_default(), cx))
            .color(params.text_color())
            .truncate()
            .into_any_element()
    }

    fn tab_content_text(&self, _: usize, _: &App) -> SharedString {
        if !self.page.title.is_empty() {
            return self.page.title.chars().take(40).collect::<String>().into();
        }
        self.current_url()
            .and_then(|url| Some(url::Url::parse(&url).ok()?.host_str()?.to_owned()))
            .unwrap_or_else(|| "Browser".into())
            .into()
    }

    fn tab_tooltip_text(&self, _: &App) -> Option<SharedString> {
        self.current_url().map(Into::into)
    }

    fn telemetry_event_text(&self) -> Option<&'static str> {
        None
    }
}
