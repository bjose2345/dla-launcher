-- A cancelled download is deleted with its files (ADR 0039, amendment of
-- 2026-12-17). Older cancelled rows already had their files deleted when they
-- were cancelled; deleting the work's staging folder again could take files a
-- later download of the same work keeps there, so these rows go as they are.
-- From here on a stored cancelled job is a cancel cut short, which the next
-- start finishes by deleting its files first.
DELETE FROM library_delivery_job WHERE status = 'cancelled';
