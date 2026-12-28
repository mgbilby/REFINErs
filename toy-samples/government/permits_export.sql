CREATE TABLE permits (
  permit_id TEXT,
  parcel_code TEXT,
  applicant TEXT,
  work_type TEXT,
  fee NUMERIC,
  status TEXT,
  issued_date TEXT
);
INSERT INTO permits VALUES ('PRM-01', '12-04-101', '  Acme Builders ', 'roof', 250.00, 'Issued', '2025-01-10');
INSERT INTO permits VALUES ('PRM-02', '12-04-101', 'Acme Builders LLC', 'ROOF', 250.00, 'issued', '01/10/2025');
INSERT INTO permits VALUES ('PRM-03', '15-08-220', 'Civic Electric', 'solar', 400.00, 'Pending', '2025-02-01');
INSERT INTO permits VALUES ('PRM-04', '18-02-014', 'Oakridge Plumbing', 'plumbing', 175.50, 'Issued', '2025-02-14');
INSERT INTO permits VALUES ('PRM-05', '19-09-302', '', 'fence', 75.00, 'Hold', '2025-03-03');
INSERT INTO permits VALUES ('PRM-06', '21-01-088', 'Metro HVAC', 'hvac', NULL, 'Pending', '2025-03-19');
INSERT INTO permits VALUES ('PRM-07', '22-07-415', 'GreenRoof Co.', 'Solar', 400.00, 'ISSUED', '2025-04-02');
INSERT INTO permits VALUES ('PRM-08', '25-03-112', 'Harbor Masonry', 'foundation', 620.00, 'Issued', '2025-04-11');
INSERT INTO permits VALUES ('PRM-09', '27-05-009', 'Civic Electric Inc', 'electrical', 310.00, 'Closed', '2025-04-27');
INSERT INTO permits VALUES ('PRM-10', '30-11-204', 'Northside Carpentry', 'deck', 190.00, 'Issued', '2025-05-08');
