//! Alexa AMAZON.DURATION time-only ISO-8601 values, bounded to one day.
//! Calendar months/years and fractional units intentionally ask clarification.
pub fn milliseconds(input: &str) -> Option<u64> {
    let value = input.strip_prefix("PT")?;
    let mut total = 0u64;
    let mut digits = String::new();
    let mut previous = 0;
    for character in value.chars() {
        if character.is_ascii_digit() {
            digits.push(character);
            if digits.len() > 8 {
                return None;
            }
            continue;
        }
        let (rank, multiplier) = match character {
            'H' => (1, 3600),
            'M' => (2, 60),
            'S' => (3, 1),
            _ => return None,
        };
        if rank <= previous {
            return None;
        }
        previous = rank;
        total = total.checked_add(digits.parse::<u64>().ok()?.checked_mul(multiplier)?)?;
        digits.clear();
    }
    if !digits.is_empty() || total == 0 || total > 86400 {
        return None;
    }
    total.checked_mul(1000)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn durations() {
        assert_eq!(milliseconds("PT30M"), Some(1800000));
        assert_eq!(milliseconds("PT1H2M3S"), Some(3723000));
        for invalid in [
            "P1M",
            "PT",
            "PT0S",
            "PT2M1H",
            "PT1M1M",
            "PT25H",
            "PT1.5S",
            "PT999999999999999H",
        ] {
            assert_eq!(milliseconds(invalid), None);
        }
    }
}
