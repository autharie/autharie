-- The first check listed the two reads only, so every admin_access.issue and
-- admin_user.issue was refused by the database and reached the console as a
-- 500. A new IamOperationKind needs its name here too: the test
-- `every_operation_kind_can_be_stored` in autharie-postgres fails until it is.
ALTER TABLE iam_requests DROP CONSTRAINT iam_requests_operation_check;
ALTER TABLE iam_requests ADD CONSTRAINT iam_requests_operation_check CHECK (
    operation IN ('applications.list', 'applications.get', 'admin_access.issue', 'admin_user.issue')
);
