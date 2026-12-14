use rusqlite::{params, Connection};
use tauri::State;

use super::{blank_to_none, optional_date, today};
use crate::error::{AppError, Result};
use crate::models::*;
use crate::AppState;

/// "No ID document on file", as a clause over `member_status`. The roster
/// filter, the dashboard tile and the Expiries list all use this one string so
/// their counts cannot drift apart.
pub(crate) const ID_DOC_MISSING: &str = "NOT has_id_document";

/// The live disciplines of the `member_status` row in scope that are no longer
/// covered, as one string joined by `\u{1f}` (see `split_names`), or NULL.
///
/// `paid_through` is the furthest date anyone is covered to, so it hides a
/// discipline that lapsed while another still runs. A discipline's date is its
/// own custom one or else the membership's latest end; with neither there is
/// nothing to have lapsed (the person simply has no membership yet, which has
/// its own badge). Lapsed means past `:grace` days, like the membership rule.
/// Binds `:today` and `:grace`; the statement must select `FROM member_status`.
const LAPSED_DISCIPLINES: &str = "(SELECT group_concat(name, char(31)) FROM (
         SELECT d.name FROM member_discipline d
          WHERE d.member_id = member_status.id AND d.removed_at IS NULL
            AND coalesce(d.expires_on,
                         (SELECT max(s.ends_on) FROM membership s
                           WHERE s.member_id = d.member_id AND s.voided_at IS NULL))
                < date(:today, '-' || :grace || ' days')))";

/// Sorted here rather than in SQL: `group_concat` does not promise to follow a
/// subquery's ORDER BY, so the order would hold by luck.
fn split_names(joined: Option<String>) -> Vec<String> {
    let mut names: Vec<String> = joined
        .map(|j| j.split('\u{1f}').map(str::to_owned).collect())
        .unwrap_or_default();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

fn grace_days(conn: &Connection) -> i64 {
    crate::db::setting(conn, "grace_days", "0")
        .parse()
        .unwrap_or(0)
}

/// Lapsed disciplines of one member. See `LAPSED_DISCIPLINES`.
fn lapsed_for(conn: &Connection, member_id: i64) -> Result<Vec<String>> {
    let joined: Option<String> = conn.query_row(
        &format!("SELECT {LAPSED_DISCIPLINES} FROM member_status WHERE id = :id"),
        rusqlite::named_params! {
            ":id": member_id, ":today": today().to_string(), ":grace": grace_days(conn),
        },
        |r| r.get(0),
    )?;
    Ok(split_names(joined))
}

/// List members, optionally filtered and searched.
///
/// The filters are expressed against the `member_status` view, so "active" and
/// "expired" always agree with what the member detail screen shows. `limit` is
/// enforced because a list screen has no business loading the whole roster.
///
/// `discipline` keeps only members who practise it, `teacher` only those who
/// list that teacher (both ignoring case); they combine with the filter and
/// the search rather than replacing them.
#[tauri::command]
pub fn members_list(
    state: State<AppState>,
    filter: Option<Filter>,
    query: Option<String>,
    discipline: Option<String>,
    teacher: Option<String>,
    limit: Option<u32>,
) -> Result<Vec<MemberRow>> {
    list(&state.db(), filter, query, discipline, teacher, limit)
}

/// `member.teachers` is free text ("Rossi, Bianchi"): one (member, teacher)
/// row per comma-separated name. ponytail: comma is the only separator, and
/// matching is exact per name; a teacher table (DECISIONS 23) replaces this.
const TEACHER_TOKENS: &str = "WITH RECURSIVE tok(member_id, name, rest) AS (
       SELECT id, '', teachers || ',' FROM member WHERE teachers IS NOT NULL
       UNION ALL
       SELECT member_id, trim(substr(rest, 1, instr(rest, ',') - 1)),
              substr(rest, instr(rest, ',') + 1)
         FROM tok WHERE rest <> '')
     SELECT member_id, name FROM tok WHERE name <> ''";

/// Teacher names in use on the roster, for the member-list filter.
#[tauri::command]
pub fn teacher_names(state: State<AppState>) -> Result<Vec<TeacherName>> {
    teacher_names_in(&state.db())
}

fn teacher_names_in(conn: &Connection) -> Result<Vec<TeacherName>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT min(t.name), count(DISTINCT t.member_id)
           FROM ({TEACHER_TOKENS}) t JOIN member_status s ON s.id = t.member_id
          GROUP BY t.name COLLATE NOCASE
          ORDER BY t.name COLLATE NOCASE"
    ))?;
    let rows = stmt.query_map([], |r| {
        Ok(TeacherName {
            name: r.get(0)?,
            members: r.get(1)?,
        })
    })?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .map_err(Into::into)
}

fn list(
    conn: &Connection,
    filter: Option<Filter>,
    query: Option<String>,
    discipline: Option<String>,
    teacher: Option<String>,
    limit: Option<u32>,
) -> Result<Vec<MemberRow>> {
    let today = today().to_string();
    let warn_days: i64 = crate::db::setting(conn, "expiry_warning_days", "7")
        .parse()
        .unwrap_or(7);

    let filter = filter.unwrap_or_default();
    let clause = match filter {
        Filter::All => "1=1",
        Filter::Active => "paid_through IS NOT NULL AND paid_through >= :today",
        Filter::Expiring => {
            "paid_through IS NOT NULL AND paid_through >= :today \
             AND paid_through <= date(:today, '+' || :warn || ' days')"
        }
        Filter::Expired => "paid_through IS NULL OR paid_through < :today",
        Filter::CertExpired => "cert_through IS NOT NULL AND cert_through < :today",
        Filter::CertMissing => "cert_through IS NULL",
        Filter::IdDocMissing => ID_DOC_MISSING,
    };

    let needle = blank_to_none(query).map(|q| format!("%{}%", q.to_lowercase()));
    let search = if needle.is_some() {
        "AND (lower(first_name) LIKE :q OR lower(last_name) LIKE :q \
          OR lower(first_name || ' ' || last_name) LIKE :q)"
    } else {
        ""
    };

    let discipline = blank_to_none(discipline);
    let practises = if discipline.is_some() {
        "AND EXISTS (SELECT 1 FROM member_discipline d
                      WHERE d.member_id = member_status.id AND d.removed_at IS NULL
                        AND d.name = :disc COLLATE NOCASE)"
    } else {
        ""
    };

    let teacher = blank_to_none(teacher);
    let taught = if teacher.is_some() {
        format!(
            "AND member_status.id IN (SELECT member_id FROM ({TEACHER_TOKENS})
                                       WHERE name = :teacher COLLATE NOCASE)"
        )
    } else {
        String::new()
    };

    let sql = format!(
        "SELECT id, first_name, last_name, phone, email, joined_on,
                paid_through, cert_through, last_checkin, has_id_document,
                {LAPSED_DISCIPLINES}
           FROM member_status
          WHERE ({clause}) {search} {practises} {taught}
          ORDER BY last_name COLLATE NOCASE, first_name COLLATE NOCASE
          LIMIT :limit"
    );

    // rusqlite errors on a named parameter the statement does not mention, and
    // which ones appear depends on the filter and whether there is a search
    // term. Binding only what the assembled SQL actually references keeps that
    // correct as new filters are added.
    let limit = limit.unwrap_or(200);
    let needle = needle.unwrap_or_default();
    let discipline = discipline.unwrap_or_default();
    let teacher = teacher.unwrap_or_default();
    let grace = grace_days(conn);
    let mut args: Vec<(&str, &dyn rusqlite::ToSql)> = vec![(":limit", &limit)];
    for (name, value) in [
        (":today", &today as &dyn rusqlite::ToSql),
        (":grace", &grace),
        (":warn", &warn_days),
        (":q", &needle),
        (":disc", &discipline),
        (":teacher", &teacher),
    ] {
        if sql.contains(name) {
            args.push((name, value));
        }
    }

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(args.as_slice(), map_member_row)?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .map_err(Into::into)
}

/// Everything the member detail screen needs, in one round trip.
#[tauri::command]
pub fn member_get(state: State<AppState>, id: i64) -> Result<MemberDetail> {
    let conn = state.db();
    let member = load_member(&conn, id)?;

    let mut stmt = conn.prepare(
        "SELECT id, member_id, starts_on, ends_on, price_cents, paid_cents,
                payment_method, note, created_at, voided_at
           FROM membership WHERE member_id = ?1
          ORDER BY starts_on DESC",
    )?;
    let memberships = stmt
        .query_map([id], map_membership)?
        .collect::<std::result::Result<Vec<_>, _>>()?;

    let mut stmt = conn.prepare(
        "SELECT id, member_id, kind, title, sha256, rel_path, mime, bytes,
                original_name, issuer, issued_on, expires_on, added_at
           FROM document WHERE member_id = ?1 AND deleted_at IS NULL
          ORDER BY added_at DESC",
    )?;
    let documents = stmt
        .query_map([id], map_document)?
        .collect::<std::result::Result<Vec<_>, _>>()?;

    let disciplines = super::disciplines::list(&conn, id)?;

    let (paid_through, cert_through, has_id_document) = conn.query_row(
        "SELECT paid_through, cert_through, has_id_document FROM member_status WHERE id = ?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;

    Ok(MemberDetail {
        member,
        memberships,
        documents,
        disciplines,
        paid_through,
        cert_through,
        has_id_document,
        lapsed_disciplines: lapsed_for(&conn, id)?,
    })
}

/// Create a member together with the disciplines chosen on the form, in one
/// transaction: a rejected discipline must not leave a half-created person.
#[tauri::command]
pub fn member_create(
    state: State<AppState>,
    input: MemberInput,
    disciplines: Vec<DisciplineInput>,
) -> Result<i64> {
    let conn = state.db();
    create(&conn, input, disciplines)
}

fn create(conn: &Connection, input: MemberInput, disciplines: Vec<DisciplineInput>) -> Result<i64> {
    let (first, last) = validate_name(&input)?;
    let birth_date = optional_date(input.birth_date, "birth_date")?;
    let card_expires_on = optional_date(input.card_expires_on, "card_expires_on")?;

    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "INSERT INTO member (first_name, last_name, national_id, birth_date, phone,
                             email, emergency_contact, emergency_phone, notes,
                             teachers, card_number, card_expires_on)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            first,
            last,
            blank_to_none(input.national_id),
            birth_date,
            blank_to_none(input.phone),
            blank_to_none(input.email),
            blank_to_none(input.emergency_contact),
            blank_to_none(input.emergency_phone),
            blank_to_none(input.notes),
            blank_to_none(input.teachers),
            blank_to_none(input.card_number),
            card_expires_on,
        ],
    )
    .map_err(duplicate_id_hint)?;

    let id = tx.last_insert_rowid();
    // Left out of the INSERT so `None` takes the column default.
    if let Some(n) = input.entries_left {
        tx.execute(
            "UPDATE member SET entries_left = ?2 WHERE id = ?1",
            params![id, n],
        )?;
    }
    for discipline in disciplines {
        super::disciplines::insert(&tx, id, discipline)?;
    }
    tx.commit()?;
    Ok(id)
}

#[tauri::command]
pub fn member_update(state: State<AppState>, id: i64, input: MemberInput) -> Result<()> {
    update(&state.db(), id, input)
}

fn update(conn: &Connection, id: i64, input: MemberInput) -> Result<()> {
    let (first, last) = validate_name(&input)?;
    let birth_date = optional_date(input.birth_date, "birth_date")?;
    let card_expires_on = optional_date(input.card_expires_on, "card_expires_on")?;

    let changed = conn
        .execute(
            "UPDATE member SET first_name = ?2, last_name = ?3, national_id = ?4,
                    birth_date = ?5, phone = ?6, email = ?7, emergency_contact = ?8,
                    emergency_phone = ?9, notes = ?10, teachers = ?11,
                    card_number = ?12, card_expires_on = ?13,
                    entries_left = coalesce(?14, entries_left)
              WHERE id = ?1 AND archived_at IS NULL",
            params![
                id,
                first,
                last,
                blank_to_none(input.national_id),
                birth_date,
                blank_to_none(input.phone),
                blank_to_none(input.email),
                blank_to_none(input.emergency_contact),
                blank_to_none(input.emergency_phone),
                blank_to_none(input.notes),
                blank_to_none(input.teachers),
                blank_to_none(input.card_number),
                card_expires_on,
                input.entries_left,
            ],
        )
        .map_err(duplicate_id_hint)?;

    if changed == 0 {
        return Err(AppError::new("member.not_found", "member does not exist").with("id", id));
    }
    Ok(())
}

/// One entry in (−1) or back (+1). The arithmetic happens in SQL, so a card
/// that has been open a while cannot write back a stale count. Returns the new
/// count; it may go negative (DECISIONS 24).
#[tauri::command]
pub fn member_entries_adjust(state: State<AppState>, id: i64, delta: i64) -> Result<i64> {
    adjust_entries(&state.db(), id, delta)
}

fn adjust_entries(conn: &Connection, id: i64, delta: i64) -> Result<i64> {
    if delta != 1 && delta != -1 {
        return Err(
            AppError::new("member.entries_step", "entries change one at a time")
                .with("delta", delta),
        );
    }
    conn.query_row(
        "UPDATE member SET entries_left = entries_left + ?2
          WHERE id = ?1 AND archived_at IS NULL
          RETURNING entries_left",
        params![id, delta],
        |r| r.get(0),
    )
    .map_err(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => {
            AppError::new("member.not_found", "member does not exist").with("id", id)
        }
        other => other.into(),
    })
}

/// Archive rather than delete. Membership history is financial record keeping
/// and health certificates may carry a statutory retention period; neither
/// should vanish because someone cancelled.
#[tauri::command]
pub fn member_archive(state: State<AppState>, id: i64) -> Result<()> {
    let conn = state.db();
    let changed = conn.execute(
        "UPDATE member SET archived_at = datetime('now','localtime')
          WHERE id = ?1 AND archived_at IS NULL",
        [id],
    )?;
    if changed == 0 {
        return Err(AppError::new("member.not_found", "member does not exist").with("id", id));
    }
    Ok(())
}

fn validate_name(input: &MemberInput) -> Result<(String, String)> {
    let first = input.first_name.trim().to_string();
    let last = input.last_name.trim().to_string();
    if first.is_empty() || last.is_empty() {
        return Err(AppError::new(
            "member.name_required",
            "first and last name are both required",
        ));
    }
    Ok((first, last))
}

/// The unique index on `national_id` is the one constraint a receptionist will
/// hit routinely, so it gets a human sentence instead of a SQLite error code.
fn duplicate_id_hint(err: rusqlite::Error) -> AppError {
    let msg = err.to_string();
    if msg.contains("idx_member_national_id") {
        AppError::new(
            "member.duplicate_national_id",
            "another member already has that ID number",
        )
    } else {
        err.into()
    }
}

pub(crate) fn load_member(conn: &Connection, id: i64) -> Result<Member> {
    conn.query_row(
        "SELECT id, first_name, last_name, national_id, birth_date, phone, email,
                emergency_contact, emergency_phone, notes, teachers,
                card_number, card_expires_on, joined_on, entries_left
           FROM member WHERE id = ?1",
        [id],
        |r| {
            Ok(Member {
                id: r.get(0)?,
                first_name: r.get(1)?,
                last_name: r.get(2)?,
                national_id: r.get(3)?,
                birth_date: r.get(4)?,
                phone: r.get(5)?,
                email: r.get(6)?,
                emergency_contact: r.get(7)?,
                emergency_phone: r.get(8)?,
                notes: r.get(9)?,
                teachers: r.get(10)?,
                card_number: r.get(11)?,
                card_expires_on: r.get(12)?,
                joined_on: r.get(13)?,
                entries_left: r.get(14)?,
            })
        },
    )
    .map_err(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => {
            AppError::new("member.not_found", "member does not exist").with("id", id)
        }
        other => other.into(),
    })
}

fn map_member_row(r: &rusqlite::Row) -> rusqlite::Result<MemberRow> {
    Ok(MemberRow {
        id: r.get(0)?,
        first_name: r.get(1)?,
        last_name: r.get(2)?,
        phone: r.get(3)?,
        email: r.get(4)?,
        joined_on: r.get(5)?,
        paid_through: r.get(6)?,
        cert_through: r.get(7)?,
        last_checkin: r.get(8)?,
        has_id_document: r.get(9)?,
        lapsed_disciplines: split_names(r.get(10)?),
    })
}

pub(crate) fn map_membership(r: &rusqlite::Row) -> rusqlite::Result<Membership> {
    Ok(Membership {
        id: r.get(0)?,
        member_id: r.get(1)?,
        starts_on: r.get(2)?,
        ends_on: r.get(3)?,
        price_cents: r.get(4)?,
        paid_cents: r.get(5)?,
        payment_method: r.get(6)?,
        note: r.get(7)?,
        created_at: r.get(8)?,
        voided_at: r.get(9)?,
    })
}

pub(crate) fn map_document(r: &rusqlite::Row) -> rusqlite::Result<Document> {
    Ok(Document {
        id: r.get(0)?,
        member_id: r.get(1)?,
        kind: r.get(2)?,
        title: r.get(3)?,
        sha256: r.get(4)?,
        rel_path: r.get(5)?,
        mime: r.get(6)?,
        bytes: r.get(7)?,
        original_name: r.get(8)?,
        issuer: r.get(9)?,
        issued_on: r.get(10)?,
        expires_on: r.get(11)?,
        added_at: r.get(12)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    fn named(first: &str) -> MemberInput {
        MemberInput {
            first_name: first.into(),
            last_name: "Lovelace".into(),
            ..Default::default()
        }
    }

    fn discipline(name: &str) -> DisciplineInput {
        DisciplineInput {
            name: name.into(),
            expires_on: None,
        }
    }

    #[test]
    fn create_stores_the_disciplines_from_the_form() {
        let conn = db::open_in_memory().unwrap();
        let id = create(
            &conn,
            named("Ada"),
            vec![discipline("Boxe"), discipline("Yoga")],
        )
        .unwrap();
        let names: Vec<String> = super::super::disciplines::list(&conn, id)
            .unwrap()
            .into_iter()
            .map(|d| d.name)
            .collect();
        assert_eq!(names, ["Boxe", "Yoga"]);
    }

    #[test]
    fn a_rejected_discipline_creates_no_member() {
        let conn = db::open_in_memory().unwrap();
        let err = create(
            &conn,
            named("Ada"),
            vec![discipline("Boxe"), discipline("BOXE")],
        )
        .unwrap_err();
        assert_eq!(err.code, "discipline.duplicate");
        let n: i64 = conn
            .query_row("SELECT count(*) FROM member", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
    }

    /// Ada and Grace box (spelled two ways), Grace also does yoga, Alan only
    /// did boxing and stopped; Grace is the one with a live membership.
    fn roster() -> Connection {
        let conn = db::open_in_memory().unwrap();
        create(&conn, named("Ada"), vec![discipline("Boxe")]).unwrap();
        let grace = create(
            &conn,
            named("Grace"),
            vec![discipline("boxe"), discipline("Yoga")],
        )
        .unwrap();
        let alan = create(&conn, named("Alan"), vec![discipline("Boxe")]).unwrap();
        conn.execute(
            "UPDATE member_discipline SET removed_at = '2026-01-01' WHERE member_id = ?1",
            [alan],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO membership (member_id, starts_on, ends_on, price_cents)
             VALUES (?1, '2026-01-01', '2099-12-31', 3000)",
            [grace],
        )
        .unwrap();
        conn
    }

    fn firsts(rows: Vec<MemberRow>) -> Vec<String> {
        rows.into_iter().map(|m| m.first_name).collect()
    }

    fn practising(conn: &Connection, filter: Filter, query: &str, d: &str) -> Vec<String> {
        firsts(
            list(
                conn,
                Some(filter),
                Some(query.into()),
                Some(d.into()),
                None,
                None,
            )
            .unwrap(),
        )
    }

    #[test]
    fn discipline_filter_ignores_case_and_removed_disciplines() {
        let conn = roster();
        assert_eq!(practising(&conn, Filter::All, "", "BOXE"), ["Ada", "Grace"]);
        assert_eq!(practising(&conn, Filter::All, "", "Yoga"), ["Grace"]);
        assert!(practising(&conn, Filter::All, "", "Pilates").is_empty());
    }

    #[test]
    fn discipline_filter_combines_with_status_and_search() {
        let conn = roster();
        assert_eq!(practising(&conn, Filter::Active, "", "Boxe"), ["Grace"]);
        assert_eq!(practising(&conn, Filter::Expired, "", "Boxe"), ["Ada"]);
        assert_eq!(practising(&conn, Filter::All, "gra", "Boxe"), ["Grace"]);
    }

    #[test]
    fn blank_discipline_means_no_discipline_filter() {
        let conn = roster();
        assert_eq!(practising(&conn, Filter::All, "", "  ").len(), 3);
        assert_eq!(
            firsts(list(&conn, None, None, None, None, None).unwrap()).len(),
            3
        );
    }

    /// Names of the disciplines flagged as lapsed, per member first name.
    fn lapsed(conn: &Connection) -> Vec<(String, Vec<String>)> {
        list(conn, None, None, None, None, None)
            .unwrap()
            .into_iter()
            .map(|m| {
                // The detail screen asks the same question by id; it must agree.
                assert_eq!(lapsed_for(conn, m.id).unwrap(), m.lapsed_disciplines);
                (m.first_name, m.lapsed_disciplines)
            })
            .collect()
    }

    /// Paid-through hides a lapsed discipline whenever something else is still
    /// covered, so the roster names the ones that are not.
    #[test]
    fn lapsed_disciplines_are_named_and_respect_grace() {
        let conn = db::open_in_memory().unwrap();
        conn.execute_batch(
            "INSERT INTO member (id, first_name, last_name) VALUES
               (1, 'Custom', 'Lapsed'), (2, 'Membership', 'Lapsed'),
               (3, 'Not', 'Started'), (4, 'Removed', 'One');
             INSERT INTO membership (member_id, starts_on, ends_on, price_cents) VALUES
               (1, '2026-01-01', date('now','localtime','+10 days'), 3000),
               (2, '2026-01-01', date('now','localtime','-10 days'), 3000),
               (4, '2026-01-01', date('now','localtime','+10 days'), 3000);
             INSERT INTO member_discipline (member_id, name, expires_on) VALUES
               (1, 'Pilates', date('now','localtime','-5 days')),
               (1, 'Yoga',    date('now','localtime','+5 days')),
               (1, 'Boxe',    NULL),
               (2, 'Pilates', date('now','localtime','+30 days')),
               (2, 'Boxe',    NULL),
               (3, 'Boxe',    NULL);
             INSERT INTO member_discipline (member_id, name, expires_on, removed_at)
               VALUES (4, 'Pilates', date('now','localtime','-5 days'), '2026-01-02 10:00:00');",
        )
        .unwrap();

        let names = |rows: Vec<(String, Vec<String>)>, who: &str| {
            rows.into_iter().find(|(n, _)| n == who).unwrap().1
        };
        let rows = lapsed(&conn);
        // A custom date that ran out while the membership is fine.
        assert_eq!(names(rows.clone(), "Custom"), ["Pilates"]);
        // The membership ended but a custom date keeps them covered: the one
        // that followed the membership is the lapsed one.
        assert_eq!(names(rows.clone(), "Membership"), ["Boxe"]);
        // Nothing to lapse before a first membership exists, and removed ones
        // are gone.
        assert!(names(rows.clone(), "Not").is_empty());
        assert!(names(rows, "Removed").is_empty());

        // Inside the grace window it is not lapsed yet.
        conn.execute(
            "UPDATE setting SET value = '10' WHERE key = 'grace_days'",
            [],
        )
        .unwrap();
        let rows = lapsed(&conn);
        assert!(names(rows.clone(), "Custom").is_empty());
        assert!(names(rows, "Membership").is_empty());
    }

    fn taught_by(conn: &Connection, t: &str) -> Vec<String> {
        firsts(list(conn, None, None, None, Some(t.into()), None).unwrap())
    }

    #[test]
    fn teacher_filter_splits_on_commas_and_ignores_case_and_spaces() {
        let conn = roster();
        conn.execute(
            "UPDATE member SET teachers = 'Rossi,  Anna Bianchi' WHERE first_name = 'Ada'",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE member SET teachers = 'rossi ,Verdi,' WHERE first_name = 'Grace'",
            [],
        )
        .unwrap();
        assert_eq!(taught_by(&conn, "ROSSI"), ["Ada", "Grace"]);
        assert_eq!(taught_by(&conn, "Anna Bianchi"), ["Ada"]);
        assert!(
            taught_by(&conn, "Bianchi").is_empty(),
            "whole names only, not substrings"
        );
        assert_eq!(taught_by(&conn, "  ").len(), 3);
    }

    #[test]
    fn teacher_names_group_spellings_and_skip_archived() {
        let conn = roster();
        conn.execute(
            "UPDATE member SET teachers = 'Rossi, Bianchi' WHERE first_name = 'Ada'",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE member SET teachers = 'rossi' WHERE first_name = 'Grace'",
            [],
        )
        .unwrap();
        conn.execute("UPDATE member SET teachers = 'Verdi', archived_at = '2026-01-01' WHERE first_name = 'Alan'", []).unwrap();
        let got: Vec<_> = teacher_names_in(&conn)
            .unwrap()
            .into_iter()
            .map(|n| (n.name, n.members))
            .collect();
        assert_eq!(got, [("Bianchi".to_string(), 1), ("Rossi".to_string(), 2)]);
    }

    fn entries(conn: &Connection, id: i64) -> i64 {
        load_member(conn, id).unwrap().entries_left
    }

    #[test]
    fn a_new_member_starts_with_ten_entries() {
        let conn = db::open_in_memory().unwrap();
        let id = create(&conn, named("Ada"), vec![]).unwrap();
        assert_eq!(entries(&conn, id), 10);
    }

    #[test]
    fn the_form_sets_entries_and_a_blank_keeps_them() {
        let conn = db::open_in_memory().unwrap();
        let id = create(
            &conn,
            MemberInput {
                entries_left: Some(4),
                ..named("Ada")
            },
            vec![],
        )
        .unwrap();
        assert_eq!(entries(&conn, id), 4);

        update(&conn, id, named("Ada")).unwrap();
        assert_eq!(entries(&conn, id), 4, "None on edit must keep the count");

        update(
            &conn,
            id,
            MemberInput {
                entries_left: Some(-2),
                ..named("Ada")
            },
        )
        .unwrap();
        assert_eq!(entries(&conn, id), -2);
    }

    /// The desk lets a member in on credit: the count goes negative and the
    /// card shows how many they owe.
    #[test]
    fn entries_go_below_zero() {
        let conn = db::open_in_memory().unwrap();
        let id = create(
            &conn,
            MemberInput {
                entries_left: Some(1),
                ..named("Ada")
            },
            vec![],
        )
        .unwrap();
        assert_eq!(adjust_entries(&conn, id, -1).unwrap(), 0);
        assert_eq!(adjust_entries(&conn, id, -1).unwrap(), -1);
        assert_eq!(adjust_entries(&conn, id, 1).unwrap(), 0);
        assert_eq!(entries(&conn, id), 0);
    }

    #[test]
    fn adjust_takes_one_step_and_a_live_member() {
        let conn = db::open_in_memory().unwrap();
        let id = create(&conn, named("Ada"), vec![]).unwrap();
        assert_eq!(
            adjust_entries(&conn, id, 5).unwrap_err().code,
            "member.entries_step"
        );
        assert_eq!(entries(&conn, id), 10);
        assert_eq!(
            adjust_entries(&conn, 999, -1).unwrap_err().code,
            "member.not_found"
        );
    }

    /// The new columns sit between `notes` and `joined_on` in the SELECT, so a
    /// shifted index would put the expiry in the card number without any error.
    #[test]
    fn load_member_maps_teachers_and_card() {
        let conn = crate::db::open_in_memory().unwrap();
        conn.execute(
            "INSERT INTO member (id, first_name, last_name, notes, teachers, card_number,
                                 card_expires_on, joined_on)
             VALUES (1, 'Ada', 'Lovelace', 'n', 'Rossi, Bianchi', 'T-042', '2026-12-31',
                     '2026-01-15')",
            [],
        )
        .unwrap();
        let m = load_member(&conn, 1).unwrap();
        assert_eq!(m.notes.as_deref(), Some("n"));
        assert_eq!(m.teachers.as_deref(), Some("Rossi, Bianchi"));
        assert_eq!(m.card_number.as_deref(), Some("T-042"));
        assert_eq!(m.card_expires_on.as_deref(), Some("2026-12-31"));
        assert_eq!(m.joined_on, "2026-01-15");
    }
}
