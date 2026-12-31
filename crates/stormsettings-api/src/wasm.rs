//! A page as a Wasm component (SET-104).

/// Make the crate's page a component: in the `lib.rs` of a `cdylib`, `export_page!(MyPage::default())`.
/// It does nothing on other targets, so the same crate can also be a native page.
///
/// It defines `stormsettings_component::dbus_call(&Call) -> Result<serde_json::Value, CallError>`,
/// for the services the manifest's capabilities name.
#[macro_export]
macro_rules! export_page {
    ($page:expr) => {
        #[cfg(target_arch = "wasm32")]
        #[allow(unsafe_code, clippy::all, missing_debug_implementations)]
        pub mod stormsettings_component {
            #[allow(unused_imports)]
            use super::*;

            // `wit/page.wit`; a macro cannot read a file of its own crate. A test compares them.
            $crate::wit_bindgen::generate!({
                inline: r#"
package stormsettings:page@0.2.0;

/// What Settings offers a page. Messages are those of the `stormsettings-api` crate, in JSON.
interface host {
    variant call-error {
        /// The page's manifest does not name this bus and service, or it was not granted (SET-105).
        denied,
        /// The service did not answer, or answered with an error.
        failed(string),
    }

    /// Call a D-Bus method: a `Call` in JSON; the reply's fields as a JSON array.
    dbus-call: func(request: string) -> result<string, call-error>;
}

/// A settings page (SET-104). It may also use WASI 0.2, in which it finds the directories it was
/// granted, and no network.
world settings-page {
    import host;

    /// Take one `ToPage` message and answer with `FromPage` messages.
    export message: func(message: string) -> list<string>;
    /// The page is being removed or Settings is closing. Release temporary state.
    export stop: func();
}
"#,
                world: "settings-page",
                runtime_path: "stormsettings_api::wit_bindgen::rt",
            });

            struct Component;

            type Boxed = ::std::boxed::Box<dyn $crate::Page>;

            /// The crate's page, whatever its type.
            struct Any(Boxed);

            impl $crate::Page for Any {
                fn start(&mut self, cx: &mut $crate::Context) {
                    self.0.start(cx);
                }
                fn available(&mut self, cx: &mut $crate::Context) -> bool {
                    self.0.available(cx)
                }
                fn render(&mut self, cx: &mut $crate::Context) -> $crate::View {
                    self.0.render(cx)
                }
                fn handle(&mut self, event: $crate::Event, cx: &mut $crate::Context) {
                    self.0.handle(event, cx);
                }
                fn stop(&mut self) {
                    self.0.stop();
                }
            }

            ::std::thread_local! {
                static DRIVER: ::std::cell::RefCell<$crate::Driver<Any>> =
                    ::std::cell::RefCell::new($crate::Driver::new(
                        Any(::std::boxed::Box::new($page)),
                        None,
                    ));
            }

            impl Guest for Component {
                fn message(message: String) -> Vec<String> {
                    let message = match $crate::serde_json::from_str(&message) {
                        Ok(m) => m,
                        Err(e) => {
                            eprintln!("a message this page cannot read: {e}");
                            return Vec::new();
                        }
                    };
                    DRIVER
                        .with_borrow_mut(|d| d.message(message))
                        .iter()
                        .filter_map(|m| $crate::serde_json::to_string(m).ok())
                        .collect()
                }
                fn stop() {
                    DRIVER.with_borrow_mut(|d| d.stop());
                }
            }

            /// Call a D-Bus service; the reply's fields are an array.
            #[allow(dead_code)]
            pub fn dbus_call(
                call: &$crate::Call,
            ) -> Result<$crate::serde_json::Value, $crate::CallError> {
                use stormsettings::page::host;
                let failed = |e: $crate::serde_json::Error| $crate::CallError::Failed(e.to_string());
                let request = $crate::serde_json::to_string(call).map_err(failed)?;
                match host::dbus_call(&request) {
                    Ok(reply) => $crate::serde_json::from_str(&reply).map_err(failed),
                    Err(host::CallError::Denied) => Err($crate::CallError::Denied),
                    Err(host::CallError::Failed(why)) => Err($crate::CallError::Failed(why)),
                }
            }

            export!(Component);
        }
    };
}

#[cfg(test)]
mod tests {
    /// The interface in the macro is that of `wit/page.wit`.
    #[test]
    fn set_104_one_interface() {
        assert!(include_str!("wasm.rs").contains(include_str!("../wit/page.wit").trim()));
    }
}
