CREATE INDEX catalog_work_enrichment_drm
    ON catalog_work_enrichment(work_code, drm_values)
    WHERE drm_values <> '[]';
