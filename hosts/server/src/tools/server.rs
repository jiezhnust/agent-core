//! Read-only tools implemented by the server host, not core.
use agent_core::Tool;
use time::{format_description::well_known::Rfc3339, OffsetDateTime, UtcOffset};

pub fn get_current_time() -> Tool {
    Tool {
        name: "get_current_time",
        description: "读取服务器当前系统时间，返回 ISO 时间、时区和 Unix 秒数。input 必须为 UTC 或 +08:00（北京时间）。询问当前时间时使用此工具，不要猜测。",
        execute: Box::new(current_time),
    }
}

fn current_time(input: &str) -> Result<String, String> {
    let offset = match input {
        "UTC" => UtcOffset::UTC,
        "+08:00" => UtcOffset::from_hms(8, 0, 0).map_err(|_| "Invalid UTC offset")?,
        _ => return Err("Expected input: UTC or +08:00".into()),
    };
    let now = OffsetDateTime::now_utc().to_offset(offset);
    let timestamp = now.format(&Rfc3339).map_err(|_| "Cannot format current time")?;
    Ok(serde_json::json!({
        "timestamp": timestamp,
        "timezone": input,
        "unix_seconds": now.unix_timestamp(),
    }).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_time_matches_clock_and_requested_offset() {
        for (zone, offset) in [("UTC", 0), ("+08:00", 8 * 3600)] {
            let before = OffsetDateTime::now_utc().unix_timestamp();
            let result = get_current_time().execute.execute(zone).unwrap();
            let after = OffsetDateTime::now_utc().unix_timestamp();
            let result: serde_json::Value = serde_json::from_str(&result).unwrap();
            let seconds = result["unix_seconds"].as_i64().unwrap();
            assert!((before..=after).contains(&seconds));
            assert_eq!(result["timezone"], zone);
            // RFC3339 carries the requested zone without changing the instant.
            assert!(result["timestamp"].as_str().unwrap().ends_with(if offset == 0 { "Z" } else { "+08:00" }));
        }
        assert!(get_current_time().execute.execute("local").is_err());
    }
}
