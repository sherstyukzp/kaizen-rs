//! Human-readable output. `--json` bypasses all of this.

use serde_json::Value;

/// Last six characters of an id: enough to address an item from the shell.
pub fn short_id(v: &Value) -> String {
    let id = v["id"].as_str().unwrap_or("");
    id[id.len().saturating_sub(6)..].to_owned()
}

fn str_of<'a>(v: &'a Value, field: &str) -> &'a str {
    v[field].as_str().unwrap_or("")
}

fn task_line(t: &Value) -> String {
    let mark = if t["completed_at"].is_null() {
        "○"
    } else {
        "✓"
    };
    let prio = match str_of(t, "priority") {
        "high" => " !!!",
        "medium" => " !!",
        "low" => " !",
        _ => "",
    };
    let mut line = format!("  {} {}  {}{}", mark, short_id(t), str_of(t, "title"), prio);
    if let Some(d) = t["due_date"].as_str() {
        line.push_str(&format!("  (due {d})"));
    } else if let Some(d) = t["scheduled_date"].as_str() {
        line.push_str(&format!("  ({d})"));
    }
    line
}

pub fn tasks(items: &[Value]) {
    if items.is_empty() {
        println!("  No tasks.");
    }
    for t in items {
        println!("{}", task_line(t));
    }
}

fn habit_line(h: &Value) -> String {
    let mark = if h["completed"] == true { "✓" } else { "·" };
    let streak = h["streak"].as_u64().unwrap_or(0);
    let mut line = format!("  {} {}  {}", mark, short_id(h), str_of(h, "title"));
    if streak > 0 {
        line.push_str(&format!("  🔥{streak}"));
    }
    if h["scheduled"] == false {
        line.push_str("  (not today)");
    }
    line
}

pub fn habits(items: &[Value]) {
    if items.is_empty() {
        println!("  No habits.");
    }
    for h in items {
        println!("{}", habit_line(h));
    }
}

fn goal_line(g: &Value) -> String {
    let pct = (g["progress"].as_f64().unwrap_or(0.0) * 100.0)
        .round()
        .clamp(0.0, 100.0) as u32;
    let filled = (pct / 10) as usize;
    let bar = format!("{}{}", "█".repeat(filled), "░".repeat(10 - filled));
    let mut line = format!(
        "  {}  {} {:>3}%  {}",
        short_id(g),
        bar,
        pct,
        str_of(g, "title")
    );
    if let Some(d) = g["days_remaining"].as_i64() {
        line.push_str(&format!("  ({d} days left)"));
    }
    line
}

pub fn goals(items: &[Value]) {
    if items.is_empty() {
        println!("  No active goals.");
    }
    for g in items {
        println!("{}", goal_line(g));
    }
}

pub fn today(v: &Value) {
    println!("Today, {}", str_of(v, "date"));
    let section = |name: &str, field: &str, line: &dyn Fn(&Value) -> String| {
        let items = v[field].as_array().map_or(&[][..], Vec::as_slice);
        if !items.is_empty() {
            println!("\n{name}");
            for i in items {
                println!("{}", line(i));
            }
        }
    };
    section("Overdue", "overdue", &task_line);
    section("Tasks", "tasks", &task_line);
    section("Habits", "habits", &habit_line);
    section("Goals", "goals", &goal_line);
    let empty = ["overdue", "tasks", "habits", "goals"]
        .iter()
        .all(|f| v[*f].as_array().is_none_or(Vec::is_empty));
    if empty {
        println!("\nNothing planned. Add a task with `kaizen add`.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lines() {
        let t = json!({"id": "0190abcdef123456", "title": "Buy milk", "priority": "high", "due_date": "2026-12-01", "completed_at": null});
        assert_eq!(task_line(&t), "  ○ 123456  Buy milk !!!  (due 2026-12-01)");
        let g = json!({"id": "abcdef", "title": "Run", "progress": 0.42, "days_remaining": 3});
        assert_eq!(
            goal_line(&g),
            "  abcdef  ████░░░░░░  42%  Run  (3 days left)"
        );
    }
}
