CREATE TABLE alert_rules (
  rule_id VARCHAR(16) PRIMARY KEY,
  service VARCHAR(64),
  severity VARCHAR(16),
  threshold_ms INT,
  enabled BOOLEAN
);

INSERT INTO alert_rules (rule_id, service, severity, threshold_ms, enabled) VALUES
  ('AL-01', 'edge-proxy', 'WARN', 250, TRUE),
  ('AL-02', 'api-gw', 'CRIT', 800, TRUE),
  ('AL-03', 'pg-writer', 'CRIT', 1000, TRUE),
  ('AL-04', 'queue-proc', 'INFO', 500, FALSE),
  ('AL-05', 'redis-edge', 'WARN', 200, TRUE);
