//! Row shapes shared with the frontend.
//!
//! Status is deliberately not a stored column anywhere. `MemberRow` carries the
//! two raw dates (`paid_through`, `cert_through`) and the UI derives the colour
//! from them, so there is exactly one place the rule lives.

use serde::{Deserialize, Serialize};
#[cfg(test)]
use ts_rs::TS;

/// Bind and read a serde-friendly unit enum through SQLite as the same string
/// its `Serialize` impl already produces, so there is one mapping to a text
/// value, not two.
macro_rules! sql_via_serde {
    ($t:ty) => {
        impl rusqlite::types::ToSql for $t {
            fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
                match serde_json::to_value(self) {
                    Ok(serde_json::Value::String(s)) => Ok(rusqlite::types::ToSqlOutput::from(s)),
                    _ => Err(rusqlite::Error::ToSqlConversionFailure(
                        "enum did not serialise to a string".into(),
                    )),
                }
            }
        }

        impl rusqlite::types::FromSql for $t {
            fn column_result(
                value: rusqlite::types::ValueRef<'_>,
            ) -> rusqlite::types::FromSqlResult<Self> {
                let s = value.as_str()?;
                serde_json::from_value(serde_json::Value::String(s.to_owned()))
                    .map_err(|e| rusqlite::types::FromSqlError::Other(Box::new(e)))
            }
        }
    };
}
pub(crate) use sql_via_serde;

#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(TS))]
#[serde(rename_all = "camelCase")]
pub struct MemberRow {
    pub id: i64,
    pub first_name: String,
    pub last_name: String,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub joined_on: String,
    /// Furthest date the member is covered to — their latest membership or a
    /// discipline's custom expiry, whichever is later — or None if they have
    /// neither. See migration 0008.
    pub paid_through: Option<String>,
    /// Expiry of the newest health certificate on file, or None if there is none.
    pub cert_through: Option<String>,
    pub last_checkin: Option<String>,
    /// Whether an ID document (`DocumentKind::IdCard`) was ever added and not
    /// deleted. Its expiry is not considered.
    pub has_id_document: bool,
    /// Names of the live disciplines the member is no longer covered for —
    /// past their own date, or past the membership they follow — beyond the
    /// grace days. Empty when none, and for one with no membership to lapse
    /// yet. `paid_through` is the furthest date, so it cannot say this.
    pub lapsed_disciplines: Vec<String>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(TS))]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub id: i64,
    pub first_name: String,
    pub last_name: String,
    pub national_id: Option<String>,
    pub birth_date: Option<String>,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub emergency_contact: Option<String>,
    pub emergency_phone: Option<String>,
    pub notes: Option<String>,
    /// Free text: there is no teacher table, and a member may have several.
    pub teachers: Option<String>,
    pub card_number: Option<String>,
    /// When the association card lapses. The form proposes 31 December.
    pub card_expires_on: Option<String>,
    pub joined_on: String,
    /// Entries left, counted down by hand. Negative: owed. See DECISIONS 24.
    pub entries_left: i64,
}

#[derive(Debug, Default, Deserialize)]
#[cfg_attr(test, derive(TS))]
#[serde(rename_all = "camelCase")]
pub struct MemberInput {
    pub first_name: String,
    pub last_name: String,
    pub national_id: Option<String>,
    pub birth_date: Option<String>,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub emergency_contact: Option<String>,
    pub emergency_phone: Option<String>,
    pub notes: Option<String>,
    pub teachers: Option<String>,
    pub card_number: Option<String>,
    pub card_expires_on: Option<String>,
    /// `None` on create takes the column default (10); on edit, keeps the count.
    pub entries_left: Option<i64>,
}

/// How a renewal was paid. `Membership.payment_method` is `None` while
/// `features.paymentMethod` is off — see `src/features.ts`.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Clone, Copy)]
#[cfg_attr(test, derive(TS))]
#[serde(rename_all = "snake_case")]
pub enum PaymentMethod {
    Cash,
    Card,
    Transfer,
}
sql_via_serde!(PaymentMethod);

#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(TS))]
#[serde(rename_all = "camelCase")]
pub struct Membership {
    pub id: i64,
    pub member_id: i64,
    pub starts_on: String,
    pub ends_on: String,
    pub price_cents: i64,
    pub paid_cents: i64,
    pub payment_method: Option<PaymentMethod>,
    pub note: Option<String>,
    pub created_at: String,
    pub voided_at: Option<String>,
}

/// What a document is. A health certificate is `HealthCert` with `expires_on`
/// set — there is no separate certificate table.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Clone, Copy)]
#[cfg_attr(test, derive(TS))]
#[serde(rename_all = "snake_case")]
pub enum DocumentKind {
    HealthCert,
    IdCard,
    Waiver,
    Contract,
    Photo,
    Receipt,
    Other,
}
sql_via_serde!(DocumentKind);

#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(TS))]
#[serde(rename_all = "camelCase")]
pub struct Document {
    pub id: i64,
    pub member_id: Option<i64>,
    pub kind: DocumentKind,
    pub title: Option<String>,
    /// `None` when the document was registered with no file attached.
    pub sha256: Option<String>,
    pub rel_path: Option<String>,
    pub mime: Option<String>,
    pub bytes: Option<i64>,
    pub original_name: Option<String>,
    pub issuer: Option<String>,
    pub issued_on: Option<String>,
    pub expires_on: Option<String>,
    pub added_at: String,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(TS))]
#[serde(rename_all = "camelCase")]
pub struct DocumentInput {
    pub member_id: i64,
    pub kind: DocumentKind,
    /// Absolute path on disk of the file being imported; it is copied, not
    /// moved. `None` (or blank) registers the document with no file attached.
    pub source_path: Option<String>,
    pub title: Option<String>,
    pub issuer: Option<String>,
    pub issued_on: Option<String>,
    pub expires_on: Option<String>,
}

/// A discipline the member practises. `expires_on` is the desk's override;
/// `through` is the date that actually applies — the override, or else the
/// membership's `paid_through`, so a renewal moves every following discipline.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(TS))]
#[serde(rename_all = "camelCase")]
pub struct Discipline {
    pub id: i64,
    pub member_id: i64,
    pub name: String,
    /// Custom expiry, or `None` when the discipline follows the membership.
    pub expires_on: Option<String>,
    /// Effective expiry; `None` only when following a member never enrolled.
    pub through: Option<String>,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(TS))]
#[serde(rename_all = "camelCase")]
pub struct DisciplineInput {
    pub name: String,
    /// `None` (or blank) makes the discipline follow the membership.
    pub expires_on: Option<String>,
}

/// One discipline name in use on the roster, for the member-list filter and
/// the name suggestions. Spellings differing only in case are one entry.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[cfg_attr(test, derive(TS))]
#[serde(rename_all = "camelCase")]
pub struct DisciplineName {
    pub name: String,
    /// Members (not archived) who practise it.
    pub members: i64,
}

/// One entry of the teacher catalogue, for Settings, the member-list filter and
/// the suggestions on the member form.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[cfg_attr(test, derive(TS))]
#[serde(rename_all = "camelCase")]
pub struct TeacherName {
    pub id: i64,
    pub name: String,
    /// Members (not archived) who list them.
    pub members: i64,
}

#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(TS))]
#[serde(rename_all = "camelCase")]
pub struct MemberDetail {
    pub member: Member,
    pub memberships: Vec<Membership>,
    pub documents: Vec<Document>,
    pub disciplines: Vec<Discipline>,
    pub paid_through: Option<String>,
    pub cert_through: Option<String>,
    pub has_id_document: bool,
    /// Names of the live disciplines the member is no longer covered for —
    /// past their own date, or past the membership they follow — beyond the
    /// grace days. Empty when none, and for one with no membership to lapse
    /// yet. `paid_through` is the furthest date, so it cannot say this.
    pub lapsed_disciplines: Vec<String>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(TS))]
#[serde(rename_all = "camelCase")]
pub struct Checkin {
    pub id: i64,
    pub member_id: i64,
    pub at: String,
    pub membership_id: Option<i64>,
    pub override_reason: Option<String>,
}

/// Which slice of the roster the members list should return.
#[derive(Debug, Default, Deserialize, PartialEq, Eq, Clone, Copy)]
#[cfg_attr(test, derive(TS))]
#[serde(rename_all = "camelCase")]
pub enum Filter {
    #[default]
    All,
    Active,
    Expiring,
    Expired,
    CertExpired,
    CertMissing,
    IdDocMissing,
}
