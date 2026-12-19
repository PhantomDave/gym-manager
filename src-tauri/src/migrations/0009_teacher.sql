-- A catalogue of teachers, loaded from Settings.
--
-- `member.teachers` stays free text ("Rossi, Bianchi"): what changes is that
-- the names now come from here, so the filter and the suggestions on the member
-- form no longer depend on what was typed on some member's card. DECISIONS 23.
--
-- NOCASE on the column makes "rossi" and "Rossi" one row for the UNIQUE index.
-- Seeded from the names already on the roster, one spelling per name.
CREATE TABLE teacher (
    id   INTEGER PRIMARY KEY,
    name TEXT NOT NULL COLLATE NOCASE UNIQUE
);

INSERT OR IGNORE INTO teacher (name)
WITH RECURSIVE tok(name, rest) AS (
       SELECT '', teachers || ',' FROM member WHERE teachers IS NOT NULL
       UNION ALL
       SELECT trim(substr(rest, 1, instr(rest, ',') - 1)),
              substr(rest, instr(rest, ',') + 1)
         FROM tok WHERE rest <> '')
SELECT min(name) FROM tok WHERE name <> '' GROUP BY name COLLATE NOCASE;
