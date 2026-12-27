//! What is wrong with the value of an input or textarea (HTML's constraint validation; Gecko's
//! dom/html/input/*InputTypes.cpp and HTMLTextAreaElement): typeMismatch, patternMismatch, tooLong,
//! tooShort, rangeUnderflow, rangeOverflow, stepMismatch and badInput. forms.rs has valueMissing.
//!
//! Nothing of this is kept: it is worked out from the attributes and the value each time, by the style
//! threads too. What needs a URL parser or a JavaScript engine comes from `VALUE_CHECKS`.
use crate::forms::*;
use crate::{Dom, NodeId};
use std::cmp::Ordering;
use std::sync::OnceLock;

/// What the program that has a URL parser and a JavaScript engine tells of a value. They can be called
/// on any thread. Without them no value has a wrong URL, domain or pattern.
pub struct ValueChecks {
    /// Whether a string is an absolute URL.
    pub is_url: fn(&str) -> bool,
    /// A domain in ASCII (NS_DomainToASCII), None for one that is not valid.
    pub domain_to_ascii: fn(&str) -> Option<String>,
    /// Whether all of a value matches a `pattern` attribute, a regular expression with the flag v: the
    /// pattern, then the value. True for a pattern that is not valid, None when there is no answer.
    pub matches_pattern: fn(&str, &str) -> Option<bool>,
}
pub static VALUE_CHECKS: OnceLock<ValueChecks> = OnceLock::new();

/// `Dom::value_errors`' bits: those of `FORM_SET_OTHER_ERRORS`, in its order.
pub const ERROR_TYPE_MISMATCH: u32 = 1 << 19;
pub const ERROR_PATTERN_MISMATCH: u32 = 1 << 20;
pub const ERROR_TOO_LONG: u32 = 1 << 21;
pub const ERROR_TOO_SHORT: u32 = 1 << 22;
pub const ERROR_RANGE_UNDERFLOW: u32 = 1 << 23;
pub const ERROR_RANGE_OVERFLOW: u32 = 1 << 24;
pub const ERROR_STEP_MISMATCH: u32 = 1 << 25;
pub const ERROR_BAD_INPUT: u32 = 1 << 26;

const DAY_MS: i128 = 86_400_000;
/// The last time a JavaScript Date can have, in ms (JS::TimeClip).
const MAX_TIME: i128 = 8_640_000_000_000_000;

/// c * 10^e, as Gecko's Decimal has the numbers of an input.
#[derive(Clone, Copy, Debug)]
struct Decimal {
    c: i128,
    e: i32,
}

impl Decimal {
    fn integer(c: i128) -> Decimal {
        Decimal { c, e: 0 }
    }

    /// HTML's valid floating-point number (HTMLInputElement::StringToDecimal): the shortest digits of the
    /// double it is.
    fn parse(v: &str) -> Option<Decimal> {
        if !input_value_is_valid("number", v) {
            return None;
        }
        let shortest = format!("{:e}", v.parse::<f64>().ok()?);
        let (mantissa, exponent) = shortest.split_once('e')?;
        let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        Some(Decimal { c: format!("{whole}{fraction}").parse().ok()?, e: exponent.parse::<i32>().ok()? - fraction.len() as i32 })
    }

    fn to_f64(self) -> f64 {
        self.to_string().parse().unwrap_or(f64::NAN)
    }

    fn cmp(self, other: Decimal) -> Ordering {
        match aligned([self, other]) {
            Some(([a, b], _)) => a.cmp(&b),
            None => self.to_f64().total_cmp(&other.to_f64()),
        }
    }
}

/// As a JavaScript number is written, "43e-1".
impl std::fmt::Display for Decimal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}e{}", self.c, self.e)
    }
}

/// The numbers as multiples of one power of ten, and its exponent. None when they are too far apart.
fn aligned<const N: usize>(numbers: [Decimal; N]) -> Option<([i128; N], i32)> {
    // (a zero has no digits to keep)
    let e = numbers.iter().filter(|n| n.c != 0).map(|n| n.e).min().unwrap_or(0);
    let mut out = [0; N];
    for (to, n) in out.iter_mut().zip(numbers) {
        if n.c != 0 {
            *to = n.c.checked_mul(10i128.checked_pow((n.e - e) as u32)?)?;
        }
    }
    Some((out, e))
}

/// The days from 1970-01-01 to a date of the Gregorian calendar.
fn days_since_1970(year: i64, month: i64, day: i64) -> i64 {
    let year = if month < 3 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let in_era = year - era * 400;
    let in_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    era * 146_097 + in_era * 365 + in_era / 4 - in_era / 100 + in_year - 719_468
}

/// The milliseconds of a valid date since 1970.
fn date_ms(v: &str) -> Option<i128> {
    let mut parts = v.split('-').map(|p| p.parse::<i64>().ok());
    let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
    Some(days_since_1970(year, month, day) as i128 * DAY_MS)
}

/// The milliseconds of a valid time since midnight.
fn time_ms(v: &str) -> Option<i128> {
    let part = |from: usize, to: usize| v.get(from..to).map_or(Some(0), |p| p.parse::<i128>().ok());
    let fraction = format!("{:0<3}", v.get(9..).unwrap_or("")).parse::<i128>().ok()?;
    Some(((part(0, 2)? * 60 + part(3, 5)?) * 60 + part(6, 8)?) * 1000 + fraction)
}

/// `v` as the number an input of type `t` makes of it (ConvertStringToNumber): of a date or time, its
/// milliseconds. None for no such value, and for a type without numbers.
fn number_of(t: &str, v: &str) -> Option<Decimal> {
    let ms = match t {
        "number" | "range" => return Decimal::parse(v),
        "date" | "time" | "datetime-local" if !input_value_is_valid(t, v) => return None,
        "date" => date_ms(v)?,
        "time" => time_ms(v)?,
        "datetime-local" => {
            let (date, time) = v.split_once(['T', ' '])?;
            date_ms(date)? + time_ms(time)?
        }
        _ => return None,
    };
    (ms <= MAX_TIME).then_some(Decimal::integer(ms))
}

/// An input's value, limits and step as numbers.
struct Limits {
    value: Option<Decimal>,
    min: Option<Decimal>,
    max: Option<Decimal>,
    /// None for step=any.
    step: Option<Decimal>,
    /// What the steps count from.
    base: Decimal,
}

impl Limits {
    /// How far the value is past a step, with the exponent of both numbers; None for a value on a step.
    fn past_step(&self) -> Option<(i128, i128, i128, i32)> {
        let ([value, step, base], e) = aligned([self.value?, self.step?, self.base])?;
        let past = (value - base).rem_euclid(step);
        (past != 0).then_some((value, step, past, e))
    }
}

/// `v` split at commas, each part without the white space around it, as Gecko's
/// HTMLSplitOnSpacesTokenizer does: no part after a comma at the end.
fn comma_tokens(v: &str) -> Vec<&str> {
    let mut tokens: Vec<&str> = v.split(',').map(trim).collect();
    if tokens.last() == Some(&"") {
        tokens.pop();
    }
    tokens
}

/// `v` without HTML's white space around it.
pub(crate) fn trim(v: &str) -> &str {
    v.trim_matches(['\t', '\n', '\x0c', '\r', ' '])
}

/// The value of an email input for the text in it.
pub(crate) fn email_value(text: &str, multiple: bool) -> String {
    let text = text.replace(['\r', '\n'], "");
    if multiple { trim(&text).split(',').map(trim).collect::<Vec<_>>().join(",") } else { trim(&text).to_string() }
}

/// An email address with its domain in ASCII, and where its `@` is, if anywhere
/// (PunycodeEncodeEmailAddress). None when a label of the domain is too long.
fn email_in_ascii(address: &str) -> Option<(String, Option<usize>)> {
    let at = address.find('@');
    let Some((user, domain)) = address.split_once('@').filter(|(_, domain)| !domain.is_empty()) else {
        return Some((address.to_string(), at));
    };
    let domain = match VALUE_CHECKS.get() {
        Some(checks) => (checks.domain_to_ascii)(domain).unwrap_or_default(),
        None => domain.to_string(),
    };
    domain.split('.').all(|label| label.len() <= 63).then(|| (format!("{user}@{domain}"), at))
}

/// EmailInputType::IsValidEmailAddress.
fn is_email(address: &str) -> bool {
    let address = trim(address);
    if address.is_empty() || address.ends_with(['.', '-']) {
        return false;
    }
    let Some((address, Some(at))) = email_in_ascii(address) else { return false };
    let (user, domain) = (&address[..at], &address[at + 1..]);
    let user_ok = |b: u8| b.is_ascii_alphanumeric() || b".!#$%&'*+-/=?^_`{|}~".contains(&b);
    // (each label is there, and does not start or end with a dash; a last dot or dash that the
    // conversion made is let through)
    let labels: Vec<&str> = domain.split('.').collect();
    let last = labels.len() - 1;
    !user.is_empty()
        && !domain.is_empty()
        && user.bytes().all(user_ok)
        && domain.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
        && labels.iter().enumerate().all(|(i, l)| !l.starts_with('-') && (i == last && i > 0 || !l.is_empty()) && (i == last || !l.ends_with('-')))
}

fn utf16_len(v: &str) -> usize {
    v.chars().map(char::len_utf16).sum()
}

impl Dom {
    /// The dirty value of an input or of a textarea someone typed in, as bridge.js gave it with
    /// `FORM_VALUE_DIRTY`.
    pub fn dirty_value(&self, id: NodeId) -> Option<&str> {
        self.dirty_values.get(&id).map(|v| &**v)
    }

    /// Keeps the dirty value of a control that has `FORM_VALUE_DIRTY`.
    pub fn set_dirty_value(&mut self, id: NodeId, value: &str) {
        self.dirty_values.insert(id, value.into());
    }

    /// Whether `value_errors` can depend on the value of a control as it is now.
    fn checks_value(&self, id: NodeId) -> bool {
        let has = |name| self.attr_in(id, 0, name).is_some();
        let has_length = || has("maxlength") || has("minlength");
        if self.is_html_element(id, "textarea") {
            return has_length();
        }
        self.is_html_element(id, "input")
            && match self.input_type(id).as_str() {
                "email" | "url" | "number" | "date" | "time" | "datetime-local" => true,
                t => is_single_line_text(t) && (has("pattern") || has_length()),
            }
    }

    /// The length limit in an attribute, None for none.
    fn length_limit(&self, id: NodeId, name: &str) -> Option<usize> {
        usize::try_from(crate::parse_html_integer(self.attr_in(id, 0, name)?, i32::MIN, i32::MAX)?).ok()
    }

    /// `v`, a number input's value attribute, as a number: also "1." and digits an English reader writes.
    /// The arena cannot read the numbers of another language (`local_number`).
    fn default_number(&self, id: NodeId, v: &str) -> Option<Decimal> {
        let is_english = |l: std::borrow::Cow<'_, str>| l.get(..2).is_some_and(|l| l.eq_ignore_ascii_case("en"));
        Decimal::parse(v).or_else(|| {
            let read = self.number_languages(id).all(is_english).then(|| local_number(v, "1.5", &|c| c.to_digit(10)));
            Decimal::parse(&read??)
        })
    }

    /// The numbers of an input that has any.
    fn limits(&self, id: NodeId) -> Option<Limits> {
        let t = self.input_type(id);
        // [the default step, the milliseconds or units of 1 of `step`]
        let (default_step, scale) = match t.as_str() {
            "number" | "range" => (1, 1),
            "date" => (1, DAY_MS),
            "time" | "datetime-local" => (60, 1000),
            _ => return None,
        };
        let attribute = |name| number_of(&t, self.attr_in(id, 0, name)?);
        let limit = |n| (t == "range").then_some(Decimal::integer(n));
        let given = self.attr_in(id, 0, "value").and_then(|v| if t == "number" { self.default_number(id, v) } else { number_of(&t, v) });
        let step = self.attr_in(id, 0, "step");
        let step = if step.is_some_and(|s| s.eq_ignore_ascii_case("any")) {
            None
        } else {
            let step = step.and_then(Decimal::parse).filter(|s| s.c > 0).unwrap_or(Decimal::integer(default_step));
            let step = if t == "date" { Decimal::integer((step.to_f64().round() as i128).max(1)) } else { step };
            Some(Decimal { c: step.c.checked_mul(scale)?, e: step.e })
        };
        let own_min = attribute("min");
        let mut limits = Limits {
            value: match self.dirty_value(id) {
                Some(v) => number_of(&t, v),
                None => given,
            },
            min: own_min.or(limit(0)),
            max: attribute("max").or(limit(100)),
            step,
            base: own_min.or(given).unwrap_or(Decimal::integer(0)),
        };
        if t == "range" {
            limits.value = Some(range_value(&limits)?);
        }
        Some(limits)
    }

    /// The validity flags of an input's or textarea's value, whether or not it is barred from constraint
    /// validation: `ERROR_*` bits, 0 for any other element.
    pub fn value_errors(&self, id: NodeId) -> u32 {
        let bit = |on: bool, error: u32| if on { error } else { 0 };
        let lengths = |v: &str| {
            let typed = self.form_state(id) & (FORM_VALUE_DIRTY | FORM_VALUE_TYPED) == FORM_VALUE_DIRTY | FORM_VALUE_TYPED;
            if !typed {
                return 0;
            }
            let length = utf16_len(v);
            bit(self.length_limit(id, "maxlength").is_some_and(|max| length > max), ERROR_TOO_LONG)
                | bit(self.length_limit(id, "minlength").is_some_and(|min| length > 0 && length < min), ERROR_TOO_SHORT)
        };
        // (most controls have none of this: no value is made for them)
        if self.is_html_element(id, "textarea") {
            return if self.checks_value(id) { self.dirty_value(id).map_or(0, lengths) } else { 0 };
        }
        if !self.is_html_element(id, "input") {
            return 0;
        }
        let t = self.input_type(id);
        if t != "range" && !self.checks_value(id) {
            return 0;
        }
        if let Some(limits) = self.limits(id) {
            let bad = t == "number" && limits.value.is_none() && self.dirty_value(id).is_some_and(|v| !v.is_empty());
            let Some(value) = limits.value else { return bit(bad, ERROR_BAD_INPUT) };
            let (mut under, mut over) = (limits.min.is_some_and(|min| value.cmp(min).is_lt()), limits.max.is_some_and(|max| value.cmp(max).is_gt()));
            if is_reversed(&t, &limits) {
                (under, over) = (under && over, under && over);
            }
            return bit(under, ERROR_RANGE_UNDERFLOW) | bit(over, ERROR_RANGE_OVERFLOW) | bit(limits.past_step().is_some(), ERROR_STEP_MISMATCH);
        }
        if !is_single_line_text(&t) {
            return 0;
        }
        let default;
        let text = match self.dirty_value(id) {
            Some(v) => v,
            None => {
                default = self.default_input_value(id).unwrap_or_default();
                &default
            }
        };
        if text.is_empty() {
            return 0;
        }
        let multiple = self.attr_in(id, 0, "multiple").is_some();
        let checks = VALUE_CHECKS.get();
        let mut errors = match t.as_str() {
            "email" => {
                let wrong = if multiple { text.trim_end_matches(['\t', '\n', '\x0c', '\r', ' ']).ends_with(',') || !comma_tokens(text).into_iter().all(is_email) } else { !is_email(text) };
                let long_label = comma_tokens(text).into_iter().any(|address| email_in_ascii(address).is_none());
                bit(wrong, ERROR_TYPE_MISMATCH) | bit(long_label, ERROR_BAD_INPUT) | lengths(&email_value(text, multiple))
            }
            "url" => bit(checks.is_some_and(|c| !(c.is_url)(text)), ERROR_TYPE_MISMATCH) | lengths(text),
            _ => lengths(text),
        };
        if let (Some(pattern), Some(checks)) = (self.attr_in(id, 0, "pattern"), checks) {
            let fails = |v: &str| (checks.matches_pattern)(pattern, v) == Some(false);
            errors |= bit(if multiple { comma_tokens(text).into_iter().any(fails) } else { fails(text) }, ERROR_PATTERN_MISMATCH);
        }
        errors
    }

    /// The numbers in the messages about an input's range and step, as JavaScript writes numbers ("-" for
    /// none) with a space between them: the least, the greatest, and the valid ones next to a value that
    /// is on no step. Those of a date or time are milliseconds.
    pub fn value_limits(&self, id: NodeId) -> String {
        let Some(limits) = self.limits(id) else { return String::new() };
        let steps = limits.past_step().map(|(value, step, past, e)| (Decimal { c: value - past, e }, Decimal { c: value - past + step, e }));
        let high = steps.map(|(_, high)| high).filter(|high| limits.max.is_none_or(|max| high.cmp(max).is_le()));
        let text = |n: Option<Decimal>| n.map_or("-".to_string(), |n| n.to_string());
        [limits.min, limits.max, steps.map(|(low, _)| low), high].map(text).join(" ")
    }
}

/// Whether a time input's range goes over midnight: the values between its limits are the wrong ones
/// (TimeInputType::HasReversedRange).
fn is_reversed(t: &str, limits: &Limits) -> bool {
    t == "time" && matches!((limits.min, limits.max), (Some(min), Some(max)) if max.cmp(min).is_lt())
}

/// The value a range input has, as HTMLInputElement::SanitizeValue corrects it: the middle of the range
/// for no number, else the nearest step in the range. None for numbers too far apart.
fn range_value(limits: &Limits) -> Option<Decimal> {
    let zero = Decimal::integer(0);
    // (one digit more than any of them has, for the halves)
    let finest = |n: Decimal| Some(Decimal { c: n.c.checked_mul(10)?, e: n.e - 1 });
    let step = limits.step.unwrap_or(Decimal::integer(1));
    let ([given, min, max, unit, base], e) =
        aligned([finest(limits.value.unwrap_or(zero))?, finest(limits.min?)?, finest(limits.max?)?, finest(step)?, finest(limits.base)?])?;
    let mut value = match limits.value {
        None if max <= min => min,
        None => min + (max - min) / 2,
        Some(_) if given < min || max < min => min,
        Some(_) => given.min(max),
    };
    if limits.step.is_some() {
        let past = (value - base).rem_euclid(unit);
        let (below, above) = (value - past, value - past + unit);
        let in_range = |n: i128| n >= min && n <= max;
        let above_is_closest = (above - value) * 2 <= unit;
        if past != 0 {
            if (above_is_closest || !in_range(below)) && in_range(above) {
                value = above;
            } else if in_range(below) {
                value = below;
            }
        }
    }
    Some(Decimal { c: value, e })
}

/// Whether an input of type `t` is a line of text, which `pattern` and the length limits apply to: also
/// month and week, which are text here as in Firefox, and an unknown type.
pub(crate) fn is_single_line_text(t: &str) -> bool {
    matches!(t, "text" | "search" | "url" | "tel" | "email" | "password" | "month" | "week") || !is_known_input_type(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The errors of an input with these attributes, its `value` typed if `typed`.
    fn errors(attrs: &[(&str, &str)], value: Option<&str>, typed: bool) -> u32 {
        VALUE_CHECKS.get_or_init(|| ValueChecks {
            is_url: |v| v.contains(':'),
            domain_to_ascii: |d| (!d.contains(' ')).then(|| d.to_string()),
            matches_pattern: |pattern, v| Some(pattern == v),
        });
        let mut d = Dom::new();
        let input = d.create_element("input");
        for (name, v) in attrs {
            d.set_attribute(input, name, v);
        }
        if let Some(v) = value {
            let bits = FORM_VALUE_DIRTY | if typed { FORM_VALUE_TYPED } else { 0 };
            d.set_form_state(input, bits, bits);
            d.set_dirty_value(input, v);
        }
        let saved = Dom::from_bytes(&d.to_bytes()).expect("restores");
        assert_eq!(saved.value_errors(input), d.value_errors(input));
        d.value_errors(input)
    }

    #[test]
    fn text_errors() {
        for (attrs, value, expected) in [
            (&[("pattern", "y")][..], "y", 0),
            (&[("pattern", "y")], "z", ERROR_PATTERN_MISMATCH),
            (&[("pattern", "y")], "", 0),
            (&[("pattern", "y"), ("multiple", "")], "y, y", 0),
            (&[("pattern", "y"), ("type", "number")], "3", 0),
            (&[("type", "url")], "a", ERROR_TYPE_MISMATCH),
            (&[("type", "url")], "a:b", 0),
            (&[("type", "email")], "a@b.c", 0),
            (&[("type", "email")], "a@b-.c", ERROR_TYPE_MISMATCH),
            (&[("type", "email")], "@b", ERROR_TYPE_MISMATCH),
            (&[("type", "email")], "a@b c", ERROR_TYPE_MISMATCH),
            (&[("type", "email"), ("multiple", "")], "a@b, c@d", 0),
            (&[("type", "email"), ("multiple", "")], "a@b,", ERROR_TYPE_MISMATCH),
            (&[("maxlength", "2")], "abc", 0),
        ] {
            assert_eq!(errors(attrs, Some(value), false), expected, "{attrs:?} {value}");
        }
        let label = format!("a@{}.c", "b".repeat(64));
        assert_eq!(errors(&[("type", "email")], Some(&label), false), ERROR_TYPE_MISMATCH | ERROR_BAD_INPUT);
        // (only what someone typed is too long or too short; a character outside the BMP counts twice)
        assert_eq!(errors(&[("maxlength", " 2x")], Some("a\u{1f600}"), true), ERROR_TOO_LONG);
        assert_eq!(errors(&[("maxlength", "-2")], Some("abc"), true), 0);
        assert_eq!(errors(&[("minlength", "4")], Some("abc"), true), ERROR_TOO_SHORT);
        assert_eq!(errors(&[("minlength", "4")], Some(""), true), 0);
        assert_eq!(errors(&[("type", "email"), ("maxlength", "3")], Some(" a@b "), true), 0);
    }

    #[test]
    fn number_errors() {
        let (under, over, step) = (ERROR_RANGE_UNDERFLOW, ERROR_RANGE_OVERFLOW, ERROR_STEP_MISMATCH);
        for (t, attrs, value, expected) in [
            ("number", &[("min", "2"), ("max", "6")][..], "1", under),
            ("number", &[("min", "2"), ("max", "6")], "6", 0),
            ("number", &[("min", "2"), ("max", "6")], "1e1", over),
            ("number", &[("min", "6"), ("max", "2")], "4", under | over),
            ("number", &[], "-", ERROR_BAD_INPUT),
            ("number", &[], "1.5", step),
            ("number", &[("step", "0.1")], "4.3", 0),
            ("number", &[("step", "0.1")], "4.35", step),
            ("number", &[("step", "Any")], "1.5", 0),
            ("number", &[("step", "3"), ("value", "1")], "4", 0),
            ("number", &[("step", "3"), ("value", "1.")], "4", 0),
            ("number", &[], "1e300", 0),
            ("number", &[("max", "1")], "1e300", over),
            ("range", &[("min", "6"), ("max", "2")], "3", over),
            ("range", &[("max", "3")], "9", 0),
            ("date", &[("min", "2020-03-01")], "2020-02-29", under),
            ("date", &[("step", "2")], "1970-01-02", step),
            ("time", &[("min", "22:00"), ("max", "06:00")], "12:00", under | over),
            ("time", &[("min", "22:00"), ("max", "06:00")], "23:00", 0),
            ("time", &[("step", "1")], "10:00:00.5", step),
            ("datetime-local", &[("max", "2020-01-01T10:00")], "2020-01-01T10:01", over),
        ] {
            let attrs: Vec<_> = attrs.iter().copied().chain([("type", t)]).collect();
            assert_eq!(errors(&attrs, Some(value), false), expected, "{attrs:?} {value}");
        }
        assert_eq!(errors(&[("type", "number"), ("value", "abc")], None, false), 0);
        assert_eq!(errors(&[("type", "number"), ("value", "1.5")], None, false), 0);
        assert_eq!(errors(&[("type", "number"), ("value", "1.5"), ("min", "1")], None, false), step);
    }

    #[test]
    fn a_copy_and_a_reset() {
        let mut d = Dom::new();
        let form = d.create_element("form");
        let input = d.create_element("input");
        d.set_attribute(input, "type", "number");
        d.append(input, form);
        d.set_form_state(input, FORM_VALUE_DIRTY | FORM_VALUE_TYPED, FORM_VALUE_DIRTY | FORM_VALUE_TYPED);
        d.set_dirty_value(input, "1.5");
        assert_eq!(d.form_selector_state(form).valid, Some(false));
        assert_eq!(d.value_limits(input), "- - 10e-1 20e-1");
        let copy = d.clone_node(form, true);
        let copied = d.children(copy).next().unwrap();
        assert_eq!((d.dirty_value(copied), d.value_errors(copied)), (Some("1.5"), ERROR_STEP_MISMATCH));
        d.set_form_state(input, FORM_VALUE_DIRTY | FORM_VALUE_EMPTY, 0);
        assert_eq!((d.dirty_value(input), d.form_state(input), d.value_errors(input)), (None, 0, 0));
        assert_eq!(d.form_selector_state(form).valid, Some(true));
    }
}
