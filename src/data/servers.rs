// SPDX-License-Identifier: GPL-3.0-only
//! Homeservers offered on the first-start picker (as in the Android app's Servers.kt).

pub struct ServerOption {
    pub name: &'static str,
    pub address: &'static str,
    pub description: &'static str,
}

pub const STANDARD: &[ServerOption] = &[
    ServerOption {
        name: "matrix.org",
        address: "matrix.org",
        description: "The largest public server, run by the Matrix.org Foundation. Free and open to everyone.",
    },
    ServerOption {
        name: "Mozilla",
        address: "mozilla.org",
        description: "Mozilla's community server. Sign in with a Mozilla account or GitHub.",
    },
];

/// Turns what someone typed into something the SDK can look up: a bare server name
/// (example.com) is kept so .well-known discovery runs, a full URL is kept as typed,
/// and a user ID (@me:example.com) is reduced to its server.
pub fn normalise(input: &str) -> String {
    let mut s = input.trim();
    if s.starts_with('@') {
        if let Some((_, server)) = s.split_once(':') {
            s = server;
        }
    }
    s.trim_end_matches('/').to_string()
}

#[cfg(test)]
mod tests {
    use super::normalise;
    #[test]
    fn normalises() {
        assert_eq!(normalise(" example.com/ "), "example.com");
        assert_eq!(normalise("@me:example.com"), "example.com");
        assert_eq!(normalise("https://matrix.example.com/"), "https://matrix.example.com");
    }
}
