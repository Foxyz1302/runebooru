//! Compact display formatting shared by every shell: byte sizes and the
//! user-facing paging error. No UI types.

/// Compact byte size for the UI: `512 B`, `1.5 KB`, `3.2 MB`, `1.25 GB`.
pub fn format_bytes(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    const GB: u64 = MB * 1024;
    if bytes < KB {
        format!("{bytes} B")
    } else if bytes < MB {
        format!("{:.1} KB", bytes as f64 / KB as f64)
    } else if bytes < GB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else {
        format!("{:.2} GB", bytes as f64 / GB as f64)
    }
}

/// Replace raw paging limits with an action the user can take.
pub fn friendly_more_error(error: &str) -> String {
    if error.contains("browsing limit") || error.contains("HTTP 408") || error.contains("HTTP 429")
    {
        "Browsing limit reached · sign in or retry later".to_owned()
    } else {
        error.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_are_compact() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(3 * 1024 * 1024), "3.0 MB");
        assert_eq!(format_bytes(5 * 1024 * 1024 * 1024 / 4), "1.25 GB");
    }

    #[test]
    fn paging_limits_get_a_friendly_message() {
        let friendly = "Browsing limit reached · sign in or retry later";
        assert_eq!(friendly_more_error("browsing limit"), friendly);
        assert_eq!(friendly_more_error("source error: HTTP 408"), friendly);
        assert_eq!(friendly_more_error("source error: HTTP 429"), friendly);
        assert_eq!(
            friendly_more_error("connection refused"),
            "connection refused"
        );
    }
}
