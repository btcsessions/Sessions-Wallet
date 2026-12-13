//! One outside site in a view of its own, on Android.
//!
//! Used for Freedomia: the user signs in on Freedomia's own page, shown in a
//! plain Android WebView inside the app (no bridge to the wallet), and the
//! sign-in stays in the app's WebView cookie store. The wallet's Rust code
//! reads that cookie to ask Freedomia for the user's own balances.
//!
//! Desktop does the same with a second Tauri window (see the app's
//! `freedomia.rs`); this plugin has nothing to do there.

use tauri::plugin::{Builder, TauriPlugin};
use tauri::Runtime;

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("siteview")
        .setup(|_app, _api| {
            #[cfg(target_os = "android")]
            {
                use tauri::Manager;
                let handle = _api.register_android_plugin("io.btcsessions.siteview", "SiteViewPlugin")?;
                _app.manage(SiteView::<R> { handle });
            }
            Ok(())
        })
        .build()
}

#[cfg(target_os = "android")]
pub struct SiteView<R: Runtime> {
    handle: tauri::plugin::PluginHandle<R>,
}

#[cfg(target_os = "android")]
mod android {
    use super::SiteView;
    use serde::de::DeserializeOwned;
    use serde::Deserialize;
    use tauri::Runtime;

    #[derive(Deserialize)]
    struct Closed {
        reached: bool,
    }

    #[derive(Deserialize)]
    struct Cookies {
        cookies: String,
    }

    #[derive(Deserialize)]
    struct Cleared {
        left: u32,
    }

    impl<R: Runtime> SiteView<R> {
        async fn call<T: DeserializeOwned>(&self, method: &str, args: serde_json::Value, fallback: &str) -> Result<T, String> {
            self.handle.run_mobile_plugin_async::<T>(method, args).await.map_err(|e| match e {
                tauri::plugin::mobile::PluginInvokeError::InvokeRejected(r) => r.message.unwrap_or_else(|| fallback.to_string()),
                other => other.to_string(),
            })
        }

        /// Show `url` and stay on `hosts`. Comes back when the view closes:
        /// `true` if a page under `close_on_path` was reached (the view
        /// closes by itself then), `false` if the user closed it first.
        ///
        /// `tor_port`: send the view's traffic through Tor's SOCKS5 port on
        /// this device. If the phone's web view can't do that, the page is
        /// not opened at all.
        pub async fn open(&self, url: &str, hosts: &[&str], close_on_path: &str, tor_port: Option<u16>) -> Result<bool, String> {
            let args = serde_json::json!({
                "url": url,
                "hosts": hosts.join(","),
                "closeOnPath": close_on_path,
                "torPort": tor_port.unwrap_or(0),
            });
            self.call::<Closed>("open", args, "Couldn't open the page").await.map(|c| c.reached)
        }

        /// The site's cookies as a `Cookie` header, sign-in ones included.
        pub async fn cookies(&self, url: &str) -> Result<String, String> {
            self.call::<Cookies>("cookies", serde_json::json!({ "url": url }), "Couldn't read the sign-in").await.map(|c| c.cookies)
        }

        /// Forget the site on this device. Returns how many cookies are left.
        pub async fn clear(&self, url: &str) -> Result<u32, String> {
            self.call::<Cleared>("clear", serde_json::json!({ "url": url }), "Couldn't sign out").await.map(|c| c.left)
        }
    }
}
