use super::{
    Context, Object, Result, Value,
    input::{clipped, id, number, object, rows, string, string_field, text},
    js_json, malformed,
    time::Calendar,
};
use crate::board_issues::ISSUE_TITLE_MAX;

#[derive(Default)]
pub(super) struct Schedule {
    pub(super) issues: Vec<Value>,
    pub(super) marks: Vec<Value>,
    pub(super) unmatched: Vec<Vec<u16>>,
}

struct ScheduleBuilder<'a, 'zone> {
    schedule: Schedule,
    context: &'a Context,
    calendar: &'a Calendar<'zone>,
    now: u64,
}

struct Span<'a> {
    start: i64,
    end: i64,
    scale: &'static str,
    label: &'a [u16],
    kind: &'a [u16],
}

impl Schedule {
    pub(super) fn parse(
        file: &Object,
        context: &Context,
        calendar: &Calendar<'_>,
        now: u64,
    ) -> Result<Self> {
        let mut builder = ScheduleBuilder {
            schedule: Self::default(),
            context,
            calendar,
            now,
        };
        if let Some(value) = file.get("twoweek").filter(|value| **value != Value::Null) {
            let table = object(value, "twoweek")?;
            builder.table(table, "bars", |row| bar(row, calendar))?;
        }
        if let Some(value) = file.get("today").filter(|value| **value != Value::Null) {
            builder.today(object(value, "today")?)?;
        }
        Ok(builder.schedule)
    }
}

impl ScheduleBuilder<'_, '_> {
    fn today(&mut self, table: &Object) -> Result<()> {
        let Some(date) = table.get("date").filter(|value| js_json::truthy(value)) else {
            return Ok(());
        };
        let date = String::from_utf16_lossy(string(date, "today.date")?);
        let calendar = self.calendar;
        self.table(table, "blocks", |row| block(row, &date, calendar))?;
        self.schedule.marks = rows(table, "marks")?
            .iter()
            .map(|row| mark(row, &date, calendar))
            .collect::<Result<_>>()?;
        Ok(())
    }

    fn table(
        &mut self,
        table: &Object,
        key: &str,
        span: impl for<'a> Fn(&'a Value) -> Result<Span<'a>>,
    ) -> Result<()> {
        for row in rows(table, "rows")? {
            let row = object(row, "row")?;
            for item in rows(row, key)? {
                self.add(string_field(row, "who")?, span(item)?);
            }
        }
        Ok(())
    }

    fn add(&mut self, who: &[u16], span: Span<'_>) {
        let mut issue = span.issue(who, self.now);
        if let Some(employee) = self.context.employee(who) {
            issue.set("owner", Value::String(employee.to_vec()));
        } else {
            issue.set("ownerLabel", Value::String(who.to_vec()));
            self.schedule.unmatched.push(who.to_vec());
        }
        self.schedule.issues.push(Value::Object(issue));
    }
}

impl Span<'_> {
    fn issue(&self, who: &[u16], now: u64) -> Object {
        let mut issue = Object::default();
        let digest = id(
            'i',
            &[
                &String::from_utf16_lossy(who),
                &self.start.to_string(),
                &self.end.to_string(),
                &String::from_utf16_lossy(self.label),
            ],
        );
        issue.set("id", digest);
        issue.set(
            "title",
            if self.label.is_empty() {
                text("(untitled)")
            } else {
                clipped(self.label, ISSUE_TITLE_MAX)
            },
        );
        let (status, tag) = classification(self.kind);
        issue.set("status", text(status));
        if status == "blocked" && !self.label.is_empty() {
            issue.set("reason", clipped(self.label, 500));
        }
        if status == "done" {
            issue.set("doneAt", Value::Number(self.end as f64));
        }
        issue.set("tags", Value::Array(tag.into_iter().map(text).collect()));
        issue.set("links", Value::Array(Vec::new()));
        issue.set("start", Value::Number(self.start as f64));
        issue.set("end", Value::Number(self.end as f64));
        issue.set("scale", text(self.scale));
        issue.set("createdAt", Value::Number(now as f64));
        issue.set("updatedAt", Value::Number(now as f64));
        issue
    }
}

fn classification(kind: &[u16]) -> (&'static str, Option<&'static str>) {
    match String::from_utf16_lossy(kind).as_str() {
        "done" => ("done", None),
        "now" => ("doing", None),
        "blocked" => ("blocked", None),
        "gate" => ("todo", Some("gate")),
        "cont" => ("doing", Some("continuous")),
        "sleep" => ("todo", Some("sleep")),
        _ => ("todo", None),
    }
}

fn bar<'a>(row: &'a Value, calendar: &Calendar<'_>) -> Result<Span<'a>> {
    let (start, end, label, kind) = tuple(row)?;
    let date = |value| string(value, "day bar date").map(String::from_utf16_lossy);
    Ok(Span {
        start: calendar.wall(&date(start)?, 7.0)?,
        end: calendar.wall(&date(end)?, 22.0)?,
        scale: "day",
        label,
        kind,
    })
}

fn block<'a>(row: &'a Value, date: &str, calendar: &Calendar<'_>) -> Result<Span<'a>> {
    let (start, end, label, kind) = tuple(row)?;
    let start = number(start, "block start")?;
    let end = number(end, "block end")?.max(start + 0.08);
    Ok(Span {
        start: calendar.wall(date, start)?,
        end: calendar.wall(date, end)?,
        scale: "hour",
        label,
        kind,
    })
}

type Slot<'a> = (&'a Value, &'a Value, &'a [u16], &'a [u16]);

fn tuple(row: &Value) -> Result<Slot<'_>> {
    let Value::Array(items) = row else {
        return Err(malformed("Expected a schedule bar or block"));
    };
    let [start, end, label, extra @ ..] = items.as_slice() else {
        return Err(malformed("Schedule entries need a start, end and label"));
    };
    let kind = match extra.first() {
        Some(Value::String(kind)) => kind.as_slice(),
        _ => &[],
    };
    Ok((start, end, string(label, "schedule label")?, kind))
}

fn mark(row: &Value, date: &str, calendar: &Calendar<'_>) -> Result<Value> {
    let [hour, label, ..] = (match row {
        Value::Array(values) => values.as_slice(),
        _ => &[],
    }) else {
        return Err(malformed("Marks need an hour and label"));
    };
    let mut mark = Object::default();
    mark.set(
        "t",
        Value::Number(calendar.wall(date, number(hour, "mark hour")?)? as f64),
    );
    mark.set("label", clipped(string(label, "mark label")?, 100));
    Ok(Value::Object(mark))
}
