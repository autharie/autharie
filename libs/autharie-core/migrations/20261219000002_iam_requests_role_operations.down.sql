DELETE FROM iam_requests WHERE operation IN (
    'roles.list', 'roles.get', 'roles.create', 'roles.update', 'roles.delete'
);
ALTER TABLE iam_requests DROP CONSTRAINT iam_requests_operation_check;
ALTER TABLE iam_requests ADD CONSTRAINT iam_requests_operation_check CHECK (
    operation IN (
        'applications.list', 'applications.get',
        'applications.create', 'applications.update', 'applications.delete',
        'applications.reveal_secret',
        'users.list', 'users.get', 'users.create', 'users.set_enabled',
        'users.reset_password', 'users.unlock', 'users.revoke_sessions', 'users.delete',
        'admin_access.issue', 'admin_user.issue', 'realms.create'
    )
);
