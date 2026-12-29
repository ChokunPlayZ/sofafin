//! Authenticated Jellyfin API requests.
//!
//! Every request that needs an answer carries a caller-defined tag, returned with the reply.

use crate::http::{Method, Request, Response, Transport};
use crate::model::ImageUrls;
use crate::playback;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::time::Duration;
use url::Url;

pub const DENIED: &str = "Sign-in failed or access was denied. Check your account and server permissions.";
pub const UNREACHABLE: &str = "Could not reach the server. Check its address and your connection.";
pub const INVALID: &str = "The server returned an invalid response. Check the Jellyfin base URL.";

pub struct Reply<T> {
    /// `None` for requests whose result does not matter.
    pub tag: Option<T>,
    pub result: Value,
    /// Empty on success.
    pub error: String,
    pub status: u16,
}

pub struct Client<T> {
    transport: Box<dyn Transport>,
    server: Option<Url>,
    token: String,
    device_id: String,
    next_id: u64,
    /// Requests made since the last `configure`; replies to older ones are ignored.
    pending: HashMap<u64, Option<T>>,
    unsent: VecDeque<T>,
}

impl<T> Client<T> {
    pub fn new(device_id: &str, transport: Box<dyn Transport>) -> Client<T> {
        Client {
            transport,
            server: None,
            token: String::new(),
            device_id: device_id.to_string(),
            next_id: 0,
            pending: HashMap::new(),
            unsent: VecDeque::new(),
        }
    }

    /// Switches server or account. Replies still in flight are dropped.
    pub fn configure(&mut self, server: Option<Url>, token: &str) {
        self.server = server;
        self.token = token.to_string();
        self.pending.clear();
        self.unsent.clear();
    }

    pub fn server(&self) -> Option<&Url> {
        self.server.as_ref()
    }
    pub fn token(&self) -> &str {
        &self.token
    }
    pub fn device_id(&self) -> &str {
        &self.device_id
    }
    pub fn images(&self) -> ImageUrls<'_> {
        ImageUrls { server: self.server.as_ref(), token: &self.token }
    }

    pub fn authorization(&self) -> String {
        let mut result = format!(
            "MediaBrowser Client=\"Sofafin\", Device=\"Steam Deck\", DeviceId=\"{}\", Version=\"{}\"",
            self.device_id,
            env!("CARGO_PKG_VERSION")
        );
        if !self.token.is_empty() {
            result += &format!(", Token=\"{}\"", self.token);
        }
        result
    }

    pub fn get(&mut self, path: &str, query: &[(&str, &str)], tag: T) {
        self.send(Method::Get, path, query, Vec::new(), Some(tag), false);
    }
    /// Sends a GET on the ordered lane so it runs strictly after queued playback reports.
    pub fn get_ordered(&mut self, path: &str, query: &[(&str, &str)], tag: T) {
        self.send(Method::Get, path, query, Vec::new(), Some(tag), true);
    }
    pub fn post(&mut self, path: &str, body: &Value, tag: Option<T>) {
        self.send(Method::Post, path, &[], body.to_string().into_bytes(), tag, false);
    }
    /// Sends a POST on the ordered lane so it runs strictly after queued playback reports.
    pub fn post_ordered(&mut self, path: &str, body: &Value, tag: Option<T>) {
        self.send(Method::Post, path, &[], body.to_string().into_bytes(), tag, true);
    }
    pub fn delete(&mut self, path: &str, query: &[(&str, &str)], tag: Option<T>) {
        self.send(Method::Delete, path, query, Vec::new(), tag, false);
    }
    /// Sends a DELETE on the ordered lane so it runs strictly after queued playback reports.
    pub fn delete_ordered(&mut self, path: &str, query: &[(&str, &str)], tag: Option<T>) {
        self.send(Method::Delete, path, query, Vec::new(), tag, true);
    }

    fn send(
        &mut self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Vec<u8>,
        tag: Option<T>,
        force_ordered: bool,
    ) {
        let Some(server) = &self.server else {
            self.unsent.extend(tag);
            return;
        };
        let mut url = playback::endpoint(server, path);
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let ordered = force_ordered || path.starts_with("Sessions/") || path.starts_with("Videos/ActiveEncodings");
        self.next_id += 1;
        self.pending.insert(self.next_id, tag);
        let authorization = self.authorization();
        self.transport.send(self.next_id, Request { method, url, body, authorization, ordered });
    }

    pub fn poll(&mut self) -> Option<Reply<T>> {
        if let Some(tag) = self.unsent.pop_front() {
            return Some(Reply { tag: Some(tag), result: Value::Null, error: UNREACHABLE.into(), status: 0 });
        }
        loop {
            let (id, response) = self.transport.poll()?;
            if let Some(tag) = self.pending.remove(&id) {
                let status = response.status;
                let (result, error) = interpret(&response);
                return Some(Reply { tag, result, error, status });
            }
        }
    }

    pub fn flush(&mut self, limit: Duration) {
        self.transport.flush(limit);
    }
}

fn interpret(response: &Response) -> (Value, String) {
    let parsed = serde_json::from_slice::<Value>(&response.body);
    let error = match response.status {
        401 | 403 => DENIED.to_string(),
        0 if response.failed => UNREACHABLE.to_string(),
        status if response.failed => format!("The server returned HTTP {status}."),
        _ if parsed.is_err() && !response.body.is_empty() => INVALID.to_string(),
        _ => String::new(),
    };
    let result = match parsed {
        Ok(Value::Array(items)) => json!({ "Items": items }),
        Ok(object @ Value::Object(_)) => object,
        _ => Value::Null,
    };
    (result, error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::FakeNetwork;

    #[test]
    fn requests_carry_identity_and_replies_are_interpreted() {
        let network = FakeNetwork::new(|request| match request.path().rsplit('/').next().unwrap() {
            "list" => FakeNetwork::json(json!([1, 2])),
            "denied" => FakeNetwork::status(403),
            "broken" => FakeNetwork::status(500),
            "html" => Response { status: 200, failed: false, body: b"<html>".to_vec() },
            "offline" => Response { failed: true, ..Response::default() },
            _ => FakeNetwork::status(204),
        });
        let mut client: Client<&str> = Client::new("device", Box::new(network.clone()));
        client.configure(Some(Url::parse("https://example.com/base").unwrap()), "token");
        let cases = [
            ("list", json!({"Items": [1, 2]}), ""),
            ("denied", Value::Null, DENIED),
            ("broken", Value::Null, "The server returned HTTP 500."),
            ("html", Value::Null, INVALID),
            ("offline", Value::Null, UNREACHABLE),
            ("empty", Value::Null, ""),
        ];
        for (path, result, error) in cases {
            client.get(path, &[("a", "b c")], path);
            let reply = client.poll().unwrap();
            assert_eq!((reply.tag, reply.result, reply.error.as_str()), (Some(path), result, error));
        }
        let request = &network.requests()[0];
        assert_eq!(request.url.as_str(), "https://example.com/base/list?a=b+c");
        assert_eq!(
            request.authorization,
            format!(
                "MediaBrowser Client=\"Sofafin\", Device=\"Steam Deck\", DeviceId=\"device\", Version=\"{}\", Token=\"token\"",
                env!("CARGO_PKG_VERSION")
            )
        );
    }

    #[test]
    fn replies_from_a_previous_configuration_are_dropped() {
        let network = FakeNetwork::new(|_| FakeNetwork::json(json!({})));
        let mut client: Client<u8> = Client::new("device", Box::new(network));
        let server = Url::parse("https://example.com").unwrap();
        client.configure(Some(server.clone()), "old");
        client.get("a", &[], 1);
        client.configure(Some(server), "new");
        client.get("b", &[], 2);
        assert_eq!(client.poll().unwrap().tag, Some(2));
        assert!(client.poll().is_none());
        client.configure(None, "");
        client.get("c", &[], 3);
        assert_eq!(client.poll().unwrap().error, UNREACHABLE);
    }
}
