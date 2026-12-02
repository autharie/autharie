DELETE FROM iam_requests WHERE operation IN ('admin_access.issue', 'admin_user.issue');
ALTER TABLE iam_requests DROP CONSTRAINT iam_requests_operation_check;
ALTER TABLE iam_requests ADD CONSTRAINT iam_requests_operation_check CHECK (
    operation IN ('applications.list', 'applications.get')
);
