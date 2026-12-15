//! The cron text of `@schedule(cron: "...")` (Platform 5.5; v1.1, X-1410): its parser, which `fortis-types` runs when a
//! program is checked (E-JOB-001 names the field at fault), and its next occurrence, which the job runner takes. The
//! reference peer is `checker/cron.py`; both run the rows of tests/cases/jobs/cron.json, whose texts give the same
//! verdicts, messages and next occurrences in both languages.
//!
//! A text is five fields separated by spaces or tabs, in UTC: minute (0-59), hour (0-23), day of month (1-31), month
//! (1-12, or JAN to DEC) and day of week (0-7, 0 and 7 both Sunday, or SUN to SAT), names in any letter case. A field
//! is `*`, a value, a range `a-b`, a step `*/n` or `a-b/n`, or a comma-separated list of those. Refused: a count of
//! fields other than five; a value or name out of its field's range; a range whose start is after its end; a step of 0
//! or wider than its field (more than its highest value less its lowest); a day of month and a day of week both written
//! other than `*` (cron would then run when either matches); a text that never fires (`0 0 30 2 *`). Not accepted: a
//! seconds field, `?`, `L`, `W`, `#`, `@daily` and the other macros, and `CRON_TZ`.
//!
//! Only one day field may be restricted, so an occurrence is a minute whose minute, hour, month, day of month and day of
//! week are each in its field's set.

/// (name, lowest, highest, names of the values from the lowest)
const FIELDS: [(&str, u32, u32, &[&str]); 5] = [
    ("minute", 0, 59, &[]),
    ("hour", 0, 23, &[]),
    ("day of month", 1, 31, &[]),
    ("month", 1, 12, &["JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"]),
    ("day of week", 0, 7, &["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"]),
];

/// The most days each month has, February's in a leap year.
const MONTH_DAYS: [u32; 12] = [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];

/// A text that fires fires within this many days (a 29 February at most eight years on).
const HORIZON_DAYS: i64 = 366 * 9;

/// A parsed cron text: each field's set as a bit mask (bit `v` for the value `v`); the days of the week 0 to 6, Sunday 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cron {
    pub minutes: u64,
    pub hours: u32,
    pub days: u32,
    pub months: u16,
    pub weekdays: u8,
}

/// A text that is no cron text: `field` names the field at fault (`fields` for their count, `days` for both day fields
/// restricted, `text` for a text that never fires), `message` says why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CronError {
    pub field: String,
    pub message: String,
}

fn err<T>(field: &str, message: String) -> Result<T, CronError> {
    Err(CronError { field: field.to_string(), message })
}

fn digits(t: &str) -> bool {
    !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit())
}

/// A string of digits as the number it writes, without leading zeros.
fn number(t: &str) -> &str {
    let n = t.trim_start_matches('0');
    if n.is_empty() { "0" } else { n }
}

fn value(text: &str, index: usize) -> Result<u32, CronError> {
    let (name, lo, hi, names) = FIELDS[index];
    let upper = text.to_ascii_uppercase();
    if let Some(i) = names.iter().position(|n| *n == upper) {
        return Ok(lo + i as u32);
    }
    if !digits(text) {
        let named = if names.is_empty() { String::new() } else { format!(" or a name from {} to {}", names[0], names[names.len() - 1]) };
        return err(name, format!("`{text}` is not a value of the {name} field: a number from {lo} to {hi}{named}"));
    }
    match text.parse::<u64>() {
        Ok(v) if (lo as u64..=hi as u64).contains(&v) => Ok(v as u32),
        _ => err(name, format!("{} is outside the {name} field, {lo} to {hi}", number(text))),
    }
}

fn field(text: &str, index: usize) -> Result<u64, CronError> {
    let (name, lo, hi, _) = FIELDS[index];
    let mut out = 0u64;
    for part in text.split(',') {
        if part.is_empty() {
            return err(name, format!("the {name} field `{text}` has an empty item in its list"));
        }
        let (base, step_text) = match part.split_once('/') {
            Some((b, s)) => (b, Some(s)),
            None => (part, None),
        };
        let (start, end) = if base == "*" {
            (lo, hi)
        } else if let Some((a, b)) = base.split_once('-') {
            // `-5` and `5-` are no ranges: the item is named whole
            let (a, b) = (if a.is_empty() { base } else { a }, if b.is_empty() { base } else { b });
            let (start, end) = (value(a, index)?, value(b, index)?);
            if start > end {
                return err(name, format!("the range `{base}` of the {name} field starts after it ends"));
            }
            (start, end)
        } else {
            if step_text.is_some() {
                return err(name, format!("the step `{part}` of the {name} field applies to `*` or a range `a-b`"));
            }
            let v = value(base, index)?;
            (v, v)
        };
        let mut step = 1u32;
        if let Some(st) = step_text {
            if !digits(st) {
                return err(name, format!("the step of `{part}` in the {name} field is not a number"));
            }
            let n = st.parse::<u64>().unwrap_or(u64::MAX);
            if n == 0 || n > (hi - lo) as u64 {
                return err(name, format!("the step {} of the {name} field is not from 1 to {}", number(st), hi - lo));
            }
            step = n as u32;
        }
        let mut v = start;
        while v <= end {
            out |= 1 << v;
            v += step;
        }
    }
    Ok(out)
}

/// The cron text's sets, or the error naming the field at fault.
pub fn parse(text: &str) -> Result<Cron, CronError> {
    let fields: Vec<&str> = text.split([' ', '\t']).filter(|f| !f.is_empty()).collect();
    if fields.len() != 5 {
        return err("fields", format!("a cron text has five fields (minute, hour, day of month, month, day of week); `{text}` has {}", fields.len()));
    }
    let mut sets = [0u64; 5];
    for (i, f) in fields.iter().enumerate() {
        sets[i] = field(f, i)?;
    }
    if fields[2] != "*" && fields[4] != "*" {
        return err("days", "the day of month and the day of week are both restricted, so cron would run on a day either matches: write one of them as `*`, or write two schedules".to_string());
    }
    // 7 is Sunday, as 0 is
    let weekdays = ((sets[4] & 0x7f) | (sets[4] >> 7 & 1)) as u8;
    let cron = Cron { minutes: sets[0], hours: sets[1] as u32, days: sets[2] as u32, months: sets[3] as u16, weekdays };
    let fires = (1..=12u32).any(|m| cron.months >> m & 1 == 1 && (1..=MONTH_DAYS[m as usize - 1]).any(|d| cron.days >> d & 1 == 1));
    if !fires {
        return err("text", format!("`{text}` never fires: no month of its months has a day of its days"));
    }
    Ok(cron)
}

/// None for a cron text, else (the field at fault, why).
pub fn check(text: &str) -> Option<(String, String)> {
    parse(text).err().map(|e| (e.field, e.message))
}

/// (year, month, day) of a day counted from 1970-01-01 (H. Hinnant's civil_from_days).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

impl Cron {
    /// The first occurrence strictly after `seconds` (Unix time, UTC), in Unix seconds: a whole minute.
    pub fn next_after(&self, seconds: i64) -> i64 {
        let mut day = seconds.div_euclid(86400);
        // the first whole minute after the instant
        let mut minute = seconds.rem_euclid(86400) / 60 + 1;
        for _ in 0..HORIZON_DAYS {
            if minute < 1440 {
                let (_, m, d) = civil(day);
                // 1970-01-01 was a Thursday
                let weekday = (day + 4).rem_euclid(7);
                if self.months >> m & 1 == 1 && self.days >> d & 1 == 1 && self.weekdays >> weekday & 1 == 1 {
                    for t in minute..1440 {
                        if self.hours >> (t / 60) & 1 == 1 && self.minutes >> (t % 60) & 1 == 1 {
                            return day * 86400 + t * 60;
                        }
                    }
                }
            }
            day += 1;
            minute = 0;
        }
        unreachable!("a cron text that never fires: parse refuses one")
    }
}

/// The first occurrence of `every:` strictly after `seconds`: the next whole multiple of the period after the Unix
/// epoch (Platform 5.5).
pub fn next_every(every_seconds: i64, seconds: i64) -> i64 {
    (seconds.div_euclid(every_seconds) + 1) * every_seconds
}
