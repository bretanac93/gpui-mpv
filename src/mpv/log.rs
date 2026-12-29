//! Passes mpv's log on, without what could be secret.

/// Pieces shorter than this are in too many harmless lines.
const SHORTEST_SECRET: usize = 6;

/// Knows the addresses and headers that were used so far.
#[derive(Default)]
pub struct Filter {
    secrets: Vec<String>,
}

impl Filter {
    /// Remembers a text and its parts, as mpv also logs file names and queries
    /// by themselves.
    pub fn add(&mut self, secret: &str) {
        let decoded = decode(secret);
        for text in [secret, &decoded] {
            let parts = text.split(['/', '\\', '?', '&', '=', '#', '@', ' ', ':', ',', ';']);
            for part in parts.chain([text]) {
                if part.len() >= SHORTEST_SECRET && !self.secrets.iter().any(|s| s == part) {
                    self.secrets.push(part.into());
                }
            }
        }
    }

    /// Remembers what is played. The whole of it and the file's name count
    /// however short they are, even if that costs harmless lines.
    pub fn add_address(&mut self, address: &str) {
        self.add(address);
        let path = address.split(['?', '#']).next().unwrap_or_default();
        let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
        for text in [address, name, &decode(name)] {
            if !text.is_empty() && !self.secrets.iter().any(|s| s == text) {
                self.secrets.push(text.into());
            }
        }
    }

    /// Whole lines are left out, as that is safer than cutting parts of them.
    /// Every URL goes, since a server can send mpv to one we don't know.
    pub fn allows(&self, line: &str) -> bool {
        !line.contains("://") && !self.secrets.iter().any(|secret| line.contains(secret))
    }
}

/// Undoes a URL's `%20` and the like.
fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let code = (bytes[index] == b'%')
            .then(|| bytes.get(index + 1..index + 3))
            .flatten()
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        decoded.push(code.unwrap_or(bytes[index]));
        index += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaves_out_lines_with_secrets() {
        let mut filter = Filter::default();
        filter.add("https://media.example/films/My%20Film.mkv?key=abc123def");
        filter.add("Bearer 0123456789");
        for line in [
            "Opening https://elsewhere.example/x",
            "Playing: My Film.mkv",
            "GET /films/x",
            "X-Key: abc123def",
            "token 0123456789",
        ] {
            assert_eq!(filter.allows(line), line == "GET /films/x", "{line}");
        }
        assert!(filter.allows("Using hardware decoding (nvdec)."));
        filter.add_address("films/x.mkv");
        assert!(!filter.allows("Cannot open file '/films/x.mkv'"));
        assert!(filter.allows("Using hardware decoding (nvdec)."));
    }
}
