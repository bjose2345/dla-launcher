-- The prepared package an applied fix belongs to (ADR 0094), by the time
-- that package was prepared: only a new preparation (an install or an
-- update) and Repair give a package a new one. NULL for a record written
-- before this column, which belongs to the package by the day rule it was
-- applied under.
ALTER TABLE library_applied_fix ADD COLUMN package_prepared_at TEXT
    CHECK (package_prepared_at IS NULL OR length(package_prepared_at) > 0);
