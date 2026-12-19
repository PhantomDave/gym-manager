//! The catalogue of teachers, kept in Settings.
//!
//! `member.teachers` is still free text ("Rossi, Bianchi"). The catalogue gives
//! the member-list filter and the suggestions on the member form one list of
//! names to draw from, and `canonical` folds whatever is typed onto it, so
//! "rossi" and "Rossi" cannot become two teachers. See DECISIONS 23.

use rusqlite::{params, Connection};
use tauri::State;

use super::members::TEACHER_TOKENS;
use crate::error::{AppError, Result};
use crate::models::TeacherName;
use crate::AppState;

/// The catalogue, with how many (non-archived) members list each teacher.
#[tauri::command]
pub fn teacher_names(state: State<AppState>) -> Result<Vec<TeacherName>> {
    names(&state.db())
}

/// Adding a name that exists, whatever its case, is a no-op.
#[tauri::command]
pub fn teacher_add(state: State<AppState>, name: String) -> Result<()> {
    add(&state.db(), &name).map(|_| ())
}

#[tauri::command]
pub fn teacher_remove(state: State<AppState>, id: i64) -> Result<()> {
    remove(&state.db(), id)
}

fn names(conn: &Connection) -> Result<Vec<TeacherName>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT t.id, t.name, count(DISTINCT m.member_id)
           FROM teacher t
           LEFT JOIN (SELECT k.member_id, k.name
                        FROM ({TEACHER_TOKENS}) k
                        JOIN member_status s ON s.id = k.member_id) m
                  ON m.name = t.name COLLATE NOCASE
          GROUP BY t.id
          ORDER BY t.name"
    ))?;
    let rows = stmt.query_map([], |r| {
        Ok(TeacherName {
            id: r.get(0)?,
            name: r.get(1)?,
            members: r.get(2)?,
        })
    })?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .map_err(Into::into)
}

/// Trim and collapse inner whitespace: "  Anna   Bianchi " -> "Anna Bianchi".
fn tidy(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Insert the name unless it exists (any case); returns the spelling on file.
fn add(conn: &Connection, name: &str) -> Result<String> {
    let name = tidy(name);
    if name.is_empty() || name.contains(',') {
        return Err(AppError::new(
            "teacher.invalid",
            "a teacher name is not empty and has no comma",
        ));
    }
    conn.execute(
        "INSERT OR IGNORE INTO teacher (name) VALUES (?1)",
        params![name],
    )?;
    Ok(conn.query_row(
        "SELECT name FROM teacher WHERE name = ?1",
        params![name],
        |r| r.get(0),
    )?)
}

/// A teacher still on someone's card stays: removing it would make the filter
/// lose members who do list them. Take it off their cards first.
fn remove(conn: &Connection, id: i64) -> Result<()> {
    let (name, members): (String, i64) = conn
        .query_row(
            &format!(
                "SELECT t.name, (SELECT count(DISTINCT k.member_id)
                                   FROM ({TEACHER_TOKENS}) k
                                   JOIN member_status s ON s.id = k.member_id
                                  WHERE k.name = t.name COLLATE NOCASE)
                   FROM teacher t WHERE t.id = ?1"
            ),
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| AppError::not_found("teacher.not_found", "no such teacher"))?;
    if members > 0 {
        return Err(
            AppError::new("teacher.in_use", "members still list this teacher")
                .with("name", name)
                .with("count", members),
        );
    }
    conn.execute("DELETE FROM teacher WHERE id = ?1", params![id])?;
    Ok(())
}

/// What goes in `member.teachers`: each name tidied, folded onto the
/// catalogue's spelling (added to it if new), repeats dropped, comma-joined.
pub(crate) fn canonical(conn: &Connection, teachers: Option<String>) -> Result<Option<String>> {
    let Some(text) = teachers else {
        return Ok(None);
    };
    let mut out: Vec<String> = Vec::new();
    for raw in text.split(',').filter(|n| !tidy(n).is_empty()) {
        let name = add(conn, raw)?;
        if !out.iter().any(|o| o.to_lowercase() == name.to_lowercase()) {
            out.push(name);
        }
    }
    Ok((!out.is_empty()).then(|| out.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    fn member(conn: &Connection, first: &str, teachers: Option<&str>, archived: bool) {
        conn.execute(
            "INSERT INTO member (first_name, last_name, teachers, archived_at)
             VALUES (?1, 'X', ?2, ?3)",
            params![first, teachers, archived.then_some("2026-01-01")],
        )
        .unwrap();
    }

    fn listed(conn: &Connection) -> Vec<(String, i64)> {
        names(conn)
            .unwrap()
            .into_iter()
            .map(|n| (n.name, n.members))
            .collect()
    }

    #[test]
    fn add_ignores_case_and_spacing_and_keeps_the_first_spelling() {
        let conn = db::open_in_memory().unwrap();
        assert_eq!(add(&conn, "  Anna   Bianchi ").unwrap(), "Anna Bianchi");
        assert_eq!(add(&conn, "anna bianchi").unwrap(), "Anna Bianchi");
        assert_eq!(listed(&conn), [("Anna Bianchi".to_string(), 0)]);
        assert_eq!(add(&conn, "  ").unwrap_err().code, "teacher.invalid");
        assert_eq!(
            add(&conn, "Rossi, Verdi").unwrap_err().code,
            "teacher.invalid"
        );
    }

    #[test]
    fn names_count_live_members_and_list_unused_teachers_too() {
        let conn = db::open_in_memory().unwrap();
        add(&conn, "Rossi").unwrap();
        add(&conn, "Verdi").unwrap();
        add(&conn, "Neri").unwrap();
        member(&conn, "Ada", Some("rossi, Verdi"), false);
        member(&conn, "Grace", Some("Rossi"), false);
        member(&conn, "Alan", Some("Verdi"), true);
        assert_eq!(
            listed(&conn),
            [("Neri".into(), 0), ("Rossi".into(), 2), ("Verdi".into(), 1)]
        );
    }

    #[test]
    fn canonical_folds_onto_the_catalogue_and_drops_repeats() {
        let conn = db::open_in_memory().unwrap();
        add(&conn, "Rossi").unwrap();
        let got = canonical(&conn, Some("rossi ,  ANNA  bianchi, Rossi,,".into())).unwrap();
        assert_eq!(got.as_deref(), Some("Rossi, ANNA bianchi"));
        // The new name joined the catalogue, so a later "anna bianchi" folds onto it.
        let again = canonical(&conn, Some("anna BIANCHI".into())).unwrap();
        assert_eq!(again.as_deref(), Some("ANNA bianchi"));
        assert_eq!(canonical(&conn, Some(" , ".into())).unwrap(), None);
        assert_eq!(canonical(&conn, None).unwrap(), None);
    }

    #[test]
    fn migration_seeds_the_catalogue_from_existing_cards() {
        // Migrate to 0008, add cards, then apply 0009 the way an upgrade would.
        let conn = Connection::open_in_memory().unwrap();
        let all = db::MIGRATIONS;
        for sql in &all[..8] {
            conn.execute_batch(sql).unwrap();
        }
        conn.execute(
            "INSERT INTO member (first_name, last_name, teachers) VALUES ('A','X','Rossi, anna  ')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO member (first_name, last_name, teachers) VALUES ('B','X','ROSSI,Verdi,')",
            [],
        )
        .unwrap();
        conn.execute_batch(all[8]).unwrap();
        let got: Vec<String> = conn
            .prepare("SELECT name FROM teacher ORDER BY name")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap();
        // One spelling per name; which one is not promised.
        let lower: Vec<_> = got.iter().map(|n| n.to_lowercase()).collect();
        assert_eq!(lower, ["anna", "rossi", "verdi"]);
    }

    #[test]
    fn remove_refuses_while_a_live_card_lists_the_teacher() {
        let conn = db::open_in_memory().unwrap();
        add(&conn, "Rossi").unwrap();
        add(&conn, "Verdi").unwrap();
        member(&conn, "Ada", Some("Rossi"), false);
        let id = |n: &str| -> i64 {
            conn.query_row("SELECT id FROM teacher WHERE name = ?1", params![n], |r| {
                r.get(0)
            })
            .unwrap()
        };
        assert_eq!(
            remove(&conn, id("Rossi")).unwrap_err().code,
            "teacher.in_use"
        );
        remove(&conn, id("Verdi")).unwrap();
        assert_eq!(listed(&conn), [("Rossi".to_string(), 1)]);
        assert_eq!(remove(&conn, 9999).unwrap_err().code, "teacher.not_found");
    }
}
