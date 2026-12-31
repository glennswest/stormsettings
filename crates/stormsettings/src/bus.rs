//! D-Bus: the calls of Wasm pages (SET-105), and the settings stormdesk-settingsd keeps (SET-115).

use std::time::Duration;

use stormdesk_platform::settings;
use stormsettings_api::{Argument, Bus, Call, CallError};
use tracing::warn;
use zbus::blocking::connection::Builder;
use zbus::zvariant::{ObjectPath, StructureBuilder, Value};

/// How long a service has to answer.
const ANSWER: Duration = Duration::from_secs(10);

/// Make a page's call; the reply's fields are a JSON array.
pub fn call(call: &Call) -> Result<String, CallError> {
    let failed = |e: zbus::Error| CallError::Failed(e.to_string());
    let connection = match call.bus {
        Bus::System => Builder::system(),
        Bus::Session => Builder::session(),
    }
    .map(|b| b.method_timeout(ANSWER))
    .and_then(Builder::build)
    .map_err(failed)?;
    call_on(&connection, call)
}

/// [`call`] on a connection that is there.
fn call_on(connection: &zbus::blocking::Connection, call: &Call) -> Result<String, CallError> {
    let failed = |e: zbus::Error| CallError::Failed(e.to_string());
    let service = connection.is_bus().then_some(call.service.as_str());
    let (path, interface) = (call.path.as_str(), Some(call.interface.as_str()));
    let method = call.method.as_str();
    let reply = if call.arguments.is_empty() {
        connection.call_method(service, path, interface, method, &())
    } else {
        let mut body = StructureBuilder::new();
        for argument in &call.arguments {
            body.push_value(value(argument)?);
        }
        let body = body.build().map_err(|e| failed(e.into()))?;
        connection.call_method(service, path, interface, method, &body)
    }
    .map_err(failed)?;
    let body = reply.body();
    let fields: Vec<serde_json::Value> = if body.is_empty() {
        Vec::new()
    } else {
        let fields: zbus::zvariant::Structure<'_> = body.deserialize().map_err(failed)?;
        fields.fields().iter().map(json).collect()
    };
    serde_json::to_string(&fields).map_err(|e| CallError::Failed(e.to_string()))
}

fn value(argument: &Argument) -> Result<Value<'_>, CallError> {
    Ok(match argument {
        Argument::Bool(v) => Value::from(*v),
        Argument::Int32(v) => Value::from(*v),
        Argument::Uint32(v) => Value::from(*v),
        Argument::Int64(v) => Value::from(*v),
        Argument::Uint64(v) => Value::from(*v),
        Argument::Double(v) => Value::from(*v),
        Argument::String(v) => Value::from(v.as_str()),
        Argument::ObjectPath(v) => ObjectPath::try_from(v.as_str())
            .map(Value::from)
            .map_err(|e| CallError::Failed(e.to_string()))?,
        Argument::Strings(v) => Value::from(v.iter().map(String::as_str).collect::<Vec<_>>()),
    })
}

fn json(value: &Value<'_>) -> serde_json::Value {
    use serde_json::Value as Json;
    match value {
        Value::U8(v) => (*v).into(),
        Value::Bool(v) => (*v).into(),
        Value::I16(v) => (*v).into(),
        Value::U16(v) => (*v).into(),
        Value::I32(v) => (*v).into(),
        Value::U32(v) => (*v).into(),
        Value::I64(v) => (*v).into(),
        Value::U64(v) => (*v).into(),
        Value::F64(v) => (*v).into(),
        Value::Str(v) => v.as_str().into(),
        Value::ObjectPath(v) => v.as_str().into(),
        Value::Signature(v) => v.to_string().into(),
        Value::Value(v) => json(v),
        Value::Array(all) => Json::Array(all.inner().iter().map(json).collect()),
        Value::Structure(s) => Json::Array(s.fields().iter().map(json).collect()),
        // JSON's names are text.
        Value::Dict(d) => Json::Object(
            d.iter()
                .map(|(k, v)| {
                    let name = match json(k) {
                        Json::String(s) => s,
                        other => other.to_string(),
                    };
                    (name, json(v))
                })
                .collect(),
        ),
        // A file descriptor means nothing to a page.
        _ => Json::Null,
    }
}

/// Access to stormdesk-settingsd on the session bus.
#[derive(Debug, Clone, Default)]
pub struct Desk {
    /// The address of a service that a test asks without a bus between.
    #[cfg(test)]
    peer: Option<String>,
}

impl Desk {
    #[cfg(test)]
    pub fn peer(address: String) -> Self {
        Self {
            peer: Some(address),
        }
    }

    async fn connect(&self) -> zbus::Result<zbus::Connection> {
        #[cfg(test)]
        if let Some(address) = &self.peer {
            let peer = zbus::connection::Builder::address(address.as_str())?;
            return peer.p2p().build().await;
        }
        zbus::Connection::session().await
    }

    /// Give `changed` the values of `keys` now and at every change, until it returns false.
    pub fn follow(
        &self,
        keys: Vec<String>,
        changed: impl FnMut(Vec<(String, String)>) -> bool + Send + 'static,
    ) {
        let desk = self.clone();
        on_a_thread(move || async move {
            let result = async {
                let connection = desk.connect().await?;
                let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
                settings::follow(&connection, &keys, changed).await
            };
            if let Err(e) = result.await {
                warn!(%e, "not following stormdesk's settings");
            }
        });
    }

    /// Store a value; `failed` gets the reason where it is not.
    pub fn store(&self, key: String, value: String, failed: impl FnOnce(String) + Send + 'static) {
        let desk = self.clone();
        on_a_thread(move || async move {
            let result = async {
                let connection = desk.connect().await?;
                settings::store(&connection, &key, &value).await
            };
            match result.await {
                Ok(()) => {}
                Err(zbus::Error::MethodError(_, Some(why), _)) => failed(why),
                Err(e) => failed(e.to_string()),
            }
        });
    }
}

fn on_a_thread<F: Future<Output = ()>>(work: impl FnOnce() -> F + Send + 'static) {
    let spawned = std::thread::Builder::new()
        .name("stormdesk settings".into())
        .spawn(move || {
            match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime.block_on(work()),
                Err(e) => warn!(%e, "no runtime for stormdesk's settings"),
            }
        });
    if let Err(e) = spawned {
        warn!(%e, "no thread for stormdesk's settings");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Service;

    #[zbus::interface(name = "org.example.Test1")]
    impl Service {
        fn describe(&self, name: &str, on: bool, count: u32, words: Vec<String>) -> (String, u32) {
            (format!("{name} {on} {}", words.join("+")), count + 1)
        }
        fn table(&self) -> std::collections::HashMap<String, Value<'static>> {
            [("speed".to_owned(), Value::from(5u32))].into()
        }
        fn nothing(&self) {}
    }

    fn pair() -> (zbus::blocking::Connection, zbus::blocking::Connection) {
        let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
        let (a, b) = [a, b]
            .map(|s| s.set_nonblocking(true).map(|()| s).unwrap())
            .into();
        // Kept for as long as the test's process: the connections run on it.
        let runtime: &'static tokio::runtime::Runtime = Box::leak(Box::new(
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap(),
        ));
        let _in = runtime.enter();
        let (a, b) = (
            tokio::net::UnixStream::from_std(a).unwrap(),
            tokio::net::UnixStream::from_std(b).unwrap(),
        );
        std::thread::spawn(move || runtime.block_on(std::future::pending::<()>()));
        let server = std::thread::spawn(move || {
            let _in = runtime.enter();
            Builder::unix_stream(a)
                .server(zbus::Guid::generate())
                .unwrap()
                .p2p()
                .serve_at("/test", Service)
                .unwrap()
                .build()
                .unwrap()
        });
        let client = Builder::unix_stream(b).p2p().build().unwrap();
        (server.join().unwrap(), client)
    }

    #[test]
    fn set_105_calls_and_replies() {
        let (_server, client) = pair();
        let ask = |method: &str, arguments| {
            let call = Call {
                bus: Bus::Session,
                service: "org.example.Test".into(),
                path: "/test".into(),
                interface: "org.example.Test1".into(),
                method: method.into(),
                arguments,
            };
            call_on(&client, &call)
        };
        let arguments = vec![
            Argument::String("a".into()),
            Argument::Bool(true),
            Argument::Uint32(4),
            Argument::Strings(vec!["x".into(), "y".into()]),
        ];
        assert_eq!(ask("Describe", arguments).unwrap(), r#"["a true x+y",5]"#);
        assert_eq!(ask("Table", vec![]).unwrap(), r#"[{"speed":5}]"#);
        assert_eq!(ask("Nothing", vec![]).unwrap(), "[]");
        assert!(matches!(ask("Missing", vec![]), Err(CallError::Failed(_))));
    }
}
