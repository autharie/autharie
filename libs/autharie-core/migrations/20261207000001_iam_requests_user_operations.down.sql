DELETE FROM iam_requests WHERE operation LIKE 'users.%';
ALTER TABLE iam_requests DROP CONSTRAINT iam_requests_operation_check;
ALTER TABLE iam_requests ADD CONSTRAINT iam_requests_operation_check CHECK (
    operation IN (
        'applications.list', 'applications.get',
        'admin_access.issue', 'admin_user.issue', 'realms.create'
    )
);
