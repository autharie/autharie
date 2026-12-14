DELETE FROM iam_requests WHERE operation = 'portal_pages.list';
ALTER TABLE iam_requests DROP CONSTRAINT iam_requests_operation_check;
ALTER TABLE iam_requests ADD CONSTRAINT iam_requests_operation_check CHECK (
    operation IN (
        'applications.list', 'applications.get',
        'applications.create', 'applications.update', 'applications.delete',
        'applications.reveal_secret',
        'roles.list', 'roles.get', 'roles.create', 'roles.update', 'roles.delete',
        'organisations.list', 'organisations.get', 'organisations.create',
        'organisations.update', 'organisations.delete',
        'email_templates.list', 'email_templates.get', 'email_templates.variables',
        'email_templates.export', 'email_templates.create', 'email_templates.rename',
        'email_templates.update', 'email_templates.delete',
        'portal_themes.list', 'portal_themes.create', 'portal_themes.update',
        'portal_themes.delete', 'portal_themes.activate', 'portal_themes.deactivate',
        'portal_pages.get', 'portal_pages.put',
        'users.list', 'users.get', 'users.create', 'users.set_enabled',
        'users.reset_password', 'users.unlock', 'users.revoke_sessions', 'users.delete',
        'admin_access.issue', 'admin_user.issue', 'realms.create'
    )
);
