//! The system's web engine (WKWebView) as an element of an editor tab.

use anyhow::{Context as _, Result};
use futures::channel::mpsc::UnboundedSender;
use gpui::{App, NativeView, Window};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{NSObject, NSObjectProtocol, ProtocolObject},
    sel,
};
use objc2_foundation::{NSError, NSString, NSURL, NSURLRequest, ns_string};
use objc2_web_kit::{
    WKNavigation, WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate, WKUIDelegate,
    WKWebView, WKWebViewConfiguration, WKWindowFeatures,
};
use std::ptr::NonNull;

pub enum PageEvent {
    Started,
    Failed(String),
    /// The page asked for a new window.
    NewTab(String),
}

#[derive(Clone, Default, PartialEq)]
pub struct PageState {
    pub url: String,
    pub title: String,
    pub loading: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
}

struct DelegateIvars {
    events: UnboundedSender<PageEvent>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and the class doesn't implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = DelegateIvars]
    struct PageDelegate;

    // SAFETY: NSObjectProtocol has no safety requirements.
    unsafe impl NSObjectProtocol for PageDelegate {}

    // SAFETY: the signatures match the protocol's.
    unsafe impl WKNavigationDelegate for PageDelegate {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide_policy(
            &self,
            _web_view: &WKWebView,
            action: &WKNavigationAction,
            decide: &block2::DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            let allowed = requested_url(action).is_some_and(|url| {
                // Pages use about: and blob: for their own frames.
                url.starts_with("about:")
                    || url.starts_with("blob:")
                    || url::Url::parse(&url).is_ok_and(|url| crate::address::allowed(&url))
            });
            decide.call((if allowed {
                WKNavigationActionPolicy::Allow
            } else {
                WKNavigationActionPolicy::Cancel
            },));
        }

        #[unsafe(method(webView:didStartProvisionalNavigation:))]
        fn started(&self, web_view: &WKWebView, _navigation: Option<&WKNavigation>) {
            // WebKit follows some failures with an empty page, which must not hide the error.
            if !page_url(web_view).is_empty() {
                self.send(PageEvent::Started);
            }
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        fn finished(&self, web_view: &WKWebView, _navigation: Option<&WKNavigation>) {
            // For a port it blocks, WebKit opens an empty page and reports no failure.
            if page_url(web_view).is_empty() {
                self.send(PageEvent::Failed(
                    "The address can't be used in a browser. Its port may be a blocked one.".into(),
                ));
            }
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn failed_to_open(
            &self,
            _web_view: &WKWebView,
            _navigation: Option<&WKNavigation>,
            error: &NSError,
        ) {
            self.failed(error);
        }

        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn failed_to_finish(
            &self,
            _web_view: &WKWebView,
            _navigation: Option<&WKNavigation>,
            error: &NSError,
        ) {
            self.failed(error);
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn crashed(&self, _web_view: &WKWebView) {
            self.send(PageEvent::Failed("The page stopped working.".into()));
        }
    }

    // SAFETY: the signatures match the protocol's.
    unsafe impl WKUIDelegate for PageDelegate {
        #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn new_window(
            &self,
            _web_view: &WKWebView,
            _configuration: &WKWebViewConfiguration,
            action: &WKNavigationAction,
            _features: &WKWindowFeatures,
        ) -> Option<Retained<WKWebView>> {
            if let Some(url) = requested_url(action)
                && url::Url::parse(&url).is_ok_and(|url| crate::address::allowed(&url))
            {
                self.send(PageEvent::NewTab(url));
            }
            None
        }
    }
);

impl PageDelegate {
    fn new(events: UnboundedSender<PageEvent>, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(DelegateIvars { events });
        // SAFETY: NSObject's init has this signature.
        unsafe { msg_send![super(this), init] }
    }

    fn send(&self, event: PageEvent) {
        // Nothing is listening once the tab is closed.
        self.ivars().events.unbounded_send(event).ok();
    }

    fn failed(&self, error: &NSError) {
        // -999 is a navigation that was stopped or replaced; 102 is one we refused.
        let code = error.code();
        if code != -999 && code != 102 {
            self.send(PageEvent::Failed(error.localizedDescription().to_string()));
        }
    }
}

fn requested_url(action: &WKNavigationAction) -> Option<String> {
    // SAFETY: called on the main thread with the live action WebKit passed in.
    let request = unsafe { action.request() };
    Some(request.URL()?.absoluteString()?.to_string())
}

/// The page's address, or nothing for an empty page.
fn page_url(web_view: &WKWebView) -> String {
    // SAFETY: only called on the main thread, where the view lives.
    unsafe { web_view.URL() }
        .and_then(|url| url.absoluteString())
        .map(|url| url.to_string())
        .filter(|url| url != "about:blank")
        .unwrap_or_default()
}

pub struct WebView {
    pub element: NativeView,
    web_view: Retained<WKWebView>,
    // The web view only keeps weak references to its delegates.
    _delegate: Retained<PageDelegate>,
}

impl WebView {
    pub fn new(
        events: UnboundedSender<PageEvent>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<Self> {
        let mtm = MainThreadMarker::new().context("web pages need the main thread")?;
        let delegate = PageDelegate::new(events, mtm);
        // SAFETY: on the main thread. The delegate outlives the web view's use of it, and the
        // view is new, so it is in no other view hierarchy.
        unsafe {
            let web_view = WKWebView::new(mtm);
            web_view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            web_view.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            web_view.setAllowsBackForwardNavigationGestures(true);
            // Right-click > Inspect Element, on the macOS versions that have it.
            if web_view.respondsToSelector(sel!(setInspectable:)) {
                let _: () = msg_send![&*web_view, setInspectable: true];
            }
            let element = NativeView::new(NonNull::from(&*web_view).cast(), window, cx)?;
            element.reserve_action::<zed_actions::command_palette::Toggle>();
            element.reserve_action::<crate::FocusAddress>();
            Ok(Self {
                element,
                web_view,
                _delegate: delegate,
            })
        }
    }

    pub fn load(&self, address: &str) {
        if let Some(url) = NSURL::URLWithString(&NSString::from_str(address)) {
            let request = NSURLRequest::requestWithURL(&url);
            // SAFETY: on the main thread, where the view lives.
            unsafe { self.web_view.loadRequest(&request) };
        }
    }

    pub fn state(&self) -> PageState {
        // SAFETY: on the main thread, where the view lives.
        unsafe {
            PageState {
                url: page_url(&self.web_view),
                title: self
                    .web_view
                    .title()
                    .map(|title| title.to_string())
                    .unwrap_or_default(),
                loading: self.web_view.isLoading(),
                can_go_back: self.web_view.canGoBack(),
                can_go_forward: self.web_view.canGoForward(),
            }
        }
    }

    pub fn back(&self) {
        // SAFETY: on the main thread, where the view lives.
        unsafe { self.web_view.goBack() };
    }

    pub fn forward(&self) {
        // SAFETY: on the main thread, where the view lives.
        unsafe { self.web_view.goForward() };
    }

    pub fn reload(&self) {
        // SAFETY: on the main thread, where the view lives.
        unsafe { self.web_view.reload() };
    }

    pub fn stop(&self) {
        // SAFETY: on the main thread, where the view lives.
        unsafe { self.web_view.stopLoading() };
    }
}

impl Drop for WebView {
    fn drop(&mut self) {
        // Closing the tab ends the page: no sound or timers left running.
        self.stop();
        self.web_view.setHidden(true);
        // SAFETY: on the main thread, where the view lives.
        unsafe {
            self.web_view.setNavigationDelegate(None);
            self.web_view.setUIDelegate(None);
            self.web_view.loadHTMLString_baseURL(ns_string!(""), None);
        }
    }
}
