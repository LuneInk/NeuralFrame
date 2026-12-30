//! Device support is advisory and is displayed alongside actual GPU names.
use std::sync::LazyLock;
pub fn blackwell(name: &str) -> bool {
    static SERIES: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?i)\bRTX\s*50\d{2}\b").unwrap());
    static PRO: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?i)\bRTX\s*PRO\b").unwrap());
    static BLACKWELL: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?i)\bBlackwell\b").unwrap());
    SERIES.is_match(name) || (PRO.is_match(name) && BLACKWELL.is_match(name))
}
pub fn supported(name: &str, driver: &str) -> bool {
    let mut parts = driver.split('.').map(|p| p.parse::<u32>().ok());
    blackwell(name)
        && matches!((parts.next(),parts.next()),(Some(Some(a)),Some(Some(b))) if a.saturating_mul(100).saturating_add(b)>=61656)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opti_driver_threshold_is_specific_to_blackwell() {
        assert!(supported("RTX 5090", "616.56"));
        assert!(!supported("RTX 5090", "616.55"));
        assert!(!supported("RTX 4090", "617.15"));
        assert!(supported("RTX PRO 6000 Blackwell", "617.15"));
    }
}
