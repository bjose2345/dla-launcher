CREATE INDEX catalog_work_enrichment_site
    ON catalog_work_enrichment(site_name COLLATE NOCASE, work_code);
