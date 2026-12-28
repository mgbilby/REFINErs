CREATE TABLE chart_of_accounts (
  account_code TEXT,
  account_name TEXT,
  account_type TEXT,
  parent_code TEXT,
  active TEXT
);
INSERT INTO chart_of_accounts VALUES ('1000', 'Cash &amp; Equivalents', 'Asset', NULL, 'true');
INSERT INTO chart_of_accounts VALUES ('1100', 'Accounts Receivable', 'asset', '1000', 'true');
INSERT INTO chart_of_accounts VALUES ('2000', 'Accounts Payable', 'Liability', NULL, 'true');
INSERT INTO chart_of_accounts VALUES ('2100', '  accrued expenses ', 'liability', '2000', 'true');
INSERT INTO chart_of_accounts VALUES ('3000', 'Retained Earnings', 'Equity', NULL, 'true');
INSERT INTO chart_of_accounts VALUES ('4000', 'Operating Revenue', 'Revenue', NULL, 'true');
INSERT INTO chart_of_accounts VALUES ('6100', 'Cloud Hosting', 'Expense', '6000', 'true');
INSERT INTO chart_of_accounts VALUES ('6200', 'Office Supplies', 'expense', '6000', 'true');
INSERT INTO chart_of_accounts VALUES ('6400', 'Legal Fees', 'Expense', '6000', 'true');
INSERT INTO chart_of_accounts VALUES ('6999', 'Legacy Suspense', 'Expense', '6000', 'false');
