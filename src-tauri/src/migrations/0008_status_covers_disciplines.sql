-- A member covered only by a discipline with its own expiry date was shown as
-- "never enrolled": `paid_through` looked at memberships alone, so a person
-- with no membership row but a custom-dated discipline had none.
--
-- `paid_through` is now the furthest date the member is covered to — the
-- latest of their live memberships' `ends_on` and their live disciplines'
-- custom `expires_on`. A discipline that follows the membership has no date of
-- its own (NULL, which `max` ignores), so it adds nothing; an earlier custom
-- date never shortens a longer membership.
--
-- Still derived, never stored (DECISIONS 3, 23). Renewal dates do not read this
-- column — `memberships.rs` takes the latest `ends_on` from `membership`
-- directly, so a discipline's date never moves where a renewal starts. The
-- Expiries screen likewise reads memberships directly for its membership rows,
-- so a custom discipline date is listed once, as the discipline.
--
-- A view cannot be altered, only replaced. Every column keeps its position;
-- only the expression behind `paid_through` changes.
DROP VIEW member_status;

CREATE VIEW member_status AS
SELECT
  m.id,
  m.first_name,
  m.last_name,
  m.phone,
  m.email,
  m.joined_on,
  (SELECT max(covered) FROM (
     SELECT s.ends_on AS covered FROM membership s
      WHERE s.member_id = m.id AND s.voided_at IS NULL
     UNION ALL
     SELECT d.expires_on FROM member_discipline d
      WHERE d.member_id = m.id AND d.removed_at IS NULL))     AS paid_through,
  (SELECT max(d.expires_on) FROM document d
     WHERE d.member_id = m.id AND d.kind = 'health_cert'
       AND d.deleted_at IS NULL)                              AS cert_through,
  (SELECT max(c.at) FROM checkin c WHERE c.member_id = m.id)  AS last_checkin,
  EXISTS (SELECT 1 FROM document d
           WHERE d.member_id = m.id AND d.kind = 'id_card'
             AND d.deleted_at IS NULL)                        AS has_id_document
FROM member m
WHERE m.archived_at IS NULL;
