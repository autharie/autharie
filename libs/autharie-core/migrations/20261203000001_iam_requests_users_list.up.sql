-- `users.list` is a new IamOperationKind, so the database has to accept its name.
ALTER TABLE iam_requests DROP CONSTRAINT iam_requests_operation_check;
ALTER TABLE iam_requests ADD CONSTRAINT iam_requests_operation_check CHECK (
    operation IN (
        'applications.list', 'applications.get', 'users.list',
        'admin_access.issue', 'admin_user.issue'
    )
);
