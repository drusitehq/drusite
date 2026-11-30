// SPDX-License-Identifier: AGPL-3.0-or-later

//! What can go wrong talking to a provider, in words a person can act on.

/// A provider call that failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AiError {
    /// The provider couldn't be reached; the message says why, in a full sentence.
    #[error("{0}")]
    Network(String),
    #[error("The provider didn't accept the key ({0}). Check it, or make a new one.")]
    Unauthorized(String),
    #[error("The provider doesn't have that ({0}). Refresh the list of models, or check the ID.")]
    NotFound(String),
    #[error("The provider is limiting requests ({0}). Try again in a minute.")]
    RateLimited(String),
    #[error("{}", refused(*status, message))]
    Refused { status: u16, message: String },
    #[error("The provider answered in a way Drusite didn't expect: {0}")]
    Malformed(String),
    #[error("{0}")]
    Unsupported(String),
    #[error("{0}")]
    Invalid(String),
}

fn refused(status: u16, message: &str) -> String {
    match status {
        413 => format!("The provider said the request was too big (error 413): {message}"),
        500.. => format!("The provider had a problem (error {status}): {message}"),
        _ => format!("The provider refused the request (error {status}): {message}"),
    }
}

impl AiError {
    pub(crate) fn network(e: &reqwest::Error) -> Self {
        let url = e.url();
        let host = url
            .and_then(|u| u.host_str())
            .unwrap_or("the provider")
            .to_owned();
        let place = match url.and_then(url::Url::port_or_known_default) {
            Some(port) if url.and_then(url::Url::port).is_some() => format!("{host}:{port}"),
            _ => host.clone(),
        };
        // Everything the error says, its causes included, to tell the cases apart. Never shown
        // as is: it names the URL, which for some APIs carries a key in its query.
        let mut chain = String::new();
        let mut source: Option<&dyn std::error::Error> = Some(e);
        while let Some(err) = source {
            chain.push_str(&err.to_string().to_ascii_lowercase());
            chain.push(' ');
            source = err.source();
        }
        // Before the name checks below: a server that calls only public addresses refuses a
        // name that resolves to a private one (split DNS, a home lab) while resolving it, so the
        // refusal arrives as a DNS error.
        if chain.contains("public addresses") {
            return Self::Network(format!(
                "{host} is on a private network address, and your server only calls public \
                 addresses for your own providers. Keep this one on a device, or ask the \
                 server's owner to allow private addresses ([ai.accounts] reach = \"any\")."
            ));
        }
        if e.is_timeout() || chain.contains("timed out") {
            return Self::Network(format!("{host} didn't answer in time."));
        }
        if chain.contains("dns error")
            || chain.contains("failed to lookup")
            || chain.contains("nodename nor servname")
            || chain.contains("name or service not known")
            || chain.contains("no such host")
        {
            if crate::address::is_network_only_name(&host) {
                return Self::Network(format!(
                    "This device can't find {host}. Names like this only work inside their own \
                     network. Use an address this device can reach, or keep the provider in your \
                     account so your server calls it."
                ));
            }
            return Self::Network(format!(
                "Couldn't find {host}. Check the address and your connection."
            ));
        }
        if chain.contains("connection refused") {
            return Self::Network(format!(
                "Nothing answered at {place}. Is the server running?"
            ));
        }
        if chain.contains("certificate") || chain.contains("unknownissuer") {
            return Self::Network(format!(
                "{host}'s certificate isn't trusted by this device. If it's from your own \
                 certificate authority, install that on this device first."
            ));
        }
        if e.is_redirect() {
            return Self::Network(format!(
                "{host} answered with a redirect. Use the address it redirects to."
            ));
        }
        Self::Network(format!(
            "Couldn't reach {host}. Check the address and your connection."
        ))
    }

    /// The error for an answer with status `status` and body `body`.
    pub(crate) fn from_status(status: u16, body: &str) -> Self {
        let message = message_of(body);
        match status {
            401 | 403 => Self::Unauthorized(message),
            404 => Self::NotFound(message),
            429 => Self::RateLimited(message),
            _ => Self::Refused { status, message },
        }
    }
}

/// The human part of an error body: vendors put it in different places.
pub(crate) fn message_of(body: &str) -> String {
    let parsed: Option<serde_json::Value> = serde_json::from_str(body).ok();
    let found = parsed.as_ref().and_then(|v| {
        let candidates = [
            &v["error"]["message"],
            &v["error"],
            &v["message"],
            &v["detail"],
            &v["detail"][0]["msg"],
        ];
        candidates
            .into_iter()
            .find_map(|c| c.as_str().map(str::to_owned))
    });
    let mut message = found.unwrap_or_else(|| body.trim().to_owned());
    if message.is_empty() {
        message = "no reason given".to_owned();
    }
    if message.len() > 300 {
        let mut end = 300;
        while !message.is_char_boundary(end) {
            end -= 1;
        }
        message.truncate(end);
        message.push('…');
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_each_vendors_message() {
        // OpenAI, Anthropic, Google, OpenRouter.
        assert_eq!(
            message_of(r#"{"error":{"message":"bad key","type":"x"}}"#),
            "bad key"
        );
        // Ollama, LM Studio.
        assert_eq!(
            message_of(r#"{"error":"model not found"}"#),
            "model not found"
        );
        // Mistral.
        assert_eq!(message_of(r#"{"message":"Unauthorized"}"#), "Unauthorized");
        // FastAPI-style servers (vLLM's validation errors).
        assert_eq!(
            message_of(r#"{"detail":[{"msg":"field required"}]}"#),
            "field required"
        );
        assert_eq!(message_of("  Bad Gateway \n"), "Bad Gateway");
        assert_eq!(message_of(""), "no reason given");
        assert!(matches!(
            AiError::from_status(401, "{}"),
            AiError::Unauthorized(_)
        ));
        assert!(matches!(
            AiError::from_status(429, ""),
            AiError::RateLimited(_)
        ));
    }
}
