//! The trusted hidden input, using the v0.4 rendering contract.
pub fn markup(token: &str) -> String {
    let escaped = token.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
        .replace('\0', "\u{fffd}").replace('\r', "&#13;").replace('"', "&quot;").replace('\'', "&#39;");
    format!("<input type=\"hidden\" name=\"_csrf\" value=\"{escaped}\">")
}
#[cfg(test)]
mod tests {
    #[test]
    fn escaping() {
        assert_eq!(super::markup("&<>\0\r\"'"), "<input type=\"hidden\" name=\"_csrf\" value=\"&amp;&lt;&gt;\u{fffd}&#13;&quot;&#39;\">");
    }
}
