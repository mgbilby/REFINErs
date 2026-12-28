CREATE TABLE schema_registry (
  dataset_id TEXT,
  owner_team TEXT,
  tier TEXT,
  retention_days INTEGER,
  sla_hours NUMERIC,
  active TEXT
);
INSERT INTO schema_registry VALUES ('ds_events_v1', 'Platform', 'gold', 365, 1.0, 'true');
INSERT INTO schema_registry VALUES ('ds_events_v2', 'platform  ', 'GOLD', 730, 0.5, 'true');
INSERT INTO schema_registry VALUES ('ds_billing_raw', 'Finance-Data', 'silver', 180, 4.0, 'true');
INSERT INTO schema_registry VALUES ('ds_billing_clean', 'finance-data', 'gold', 2555, 2.0, 'true');
INSERT INTO schema_registry VALUES ('ds_catalog_marc', 'Library-Ops', 'gold', 1825, 12.0, 'true');
INSERT INTO schema_registry VALUES ('ds_orcid_sync', 'Research-IT', 'silver', 365, 24.0, 'true');
INSERT INTO schema_registry VALUES ('ds_temp_stage', 'Platform', 'bronze', 7, NULL, 'false');
INSERT INTO schema_registry VALUES ('ds_foia_public', 'Civic-Data', 'gold', 3650, 24.0, 'true');
INSERT INTO schema_registry VALUES ('ds_audit_log', 'Security', 'gold', 2555, 0.25, 'true');
INSERT INTO schema_registry VALUES ('ds_legacy_dump', 'Platform', 'bronze', 30, 48.0, 'false');
