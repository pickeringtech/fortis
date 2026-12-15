//! The cron text of `@schedule(cron:)` (Platform 5.5; X-1410): `fortis_runtime::cron`'s verdicts, messages and next
//! occurrences over tests/cases/jobs/cron.json, which checker/cron.py runs too.
use fortis_runtime::cron;
use fortis_testkit::Json;

/// Unix seconds of `YYYY-MM-DDTHH:MM:SSZ` (H. Hinnant's days_from_civil).
fn seconds(text: &str) -> i64 {
    let n = |a: usize, b: usize| text[a..b].parse::<i64>().unwrap();
    let (y, m, d) = (n(0, 4), n(5, 7), n(8, 10));
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    (era * 146097 + doe - 719468) * 86400 + n(11, 13) * 3600 + n(14, 16) * 60 + n(17, 19)
}

fn check(input: &Json, expect: &Json) {
    let text = input.get("text").unwrap().as_str().unwrap();
    let Some(Json::Arr(next)) = expect.get("next") else {
        let field = expect.get("field").unwrap().as_str().unwrap();
        let message = expect.get("message").unwrap().as_str().unwrap();
        assert_eq!(cron::check(text), Some((field.to_string(), message.to_string())), "{text}");
        return;
    };
    let c = cron::parse(text).unwrap_or_else(|e| panic!("{text}: {e:?}"));
    let mut t = seconds(input.get("from").unwrap().as_str().unwrap());
    for want in next {
        t = c.next_after(t);
        assert_eq!(t, seconds(want.as_str().unwrap()), "{text}");
    }
}

fortis_testkit::case_tests!("jobs/cron.json", check;
    nightly_at_three,
    every_minute,
    on_the_minute_is_strictly_after,
    seconds_before_the_minute,
    every_quarter_hour,
    weekdays_at_half_past_seven,
    names_in_any_case,
    sunday_as_seven,
    sunday_as_zero,
    first_of_the_month,
    leap_day,
    leap_day_across_a_century,
    thirty_first_skips_short_months,
    range_with_a_step,
    a_list_of_items,
    months_by_name,
    tabs_and_spaces_separate,
    year_end,
    before_the_epoch,
    four_fields,
    six_fields_with_seconds,
    empty_text,
    macro_refused,
    time_zone_refused,
    minute_out_of_range,
    hour_out_of_range,
    day_zero,
    month_thirteen,
    weekday_eight,
    unknown_name,
    name_in_the_wrong_field,
    question_mark,
    last_day,
    nearest_weekday,
    nth_weekday,
    negative_value,
    range_reversed,
    names_reversed,
    step_zero,
    step_wider_than_the_field,
    step_on_a_value,
    step_not_a_number,
    empty_list_item,
    both_days_restricted,
    both_days_with_steps,
    never_fires_february_thirtieth,
    never_fires_thirty_first_of_short_months,
    leading_zeros_out_of_range,
    huge_number
);

#[test]
fn every_is_epoch_aligned() {
    for (every, start) in [(3600, 1_765_290_600), (900, -1), (1, 0), (86400, 86399)] {
        let t = cron::next_every(every, start);
        assert_eq!(t.rem_euclid(every), 0);
        assert!(start < t && t <= start + every);
    }
}
