# Support tickets, sent to an external ERP

Status: draft, local. Never committed (docs/ stays untracked).

## Intent

A customer opens a support request from the console. Autharie keeps it, and sends
it to an external ERP over HTTP, with every message that follows on the
conversation. The ERP's webhook URL is configured in Autharie's own configuration.

## What the console lets a customer do today (read from the mock)

- Open a ticket about the organisation or about one deployment: category, severity
  (`blocked`, `degraded`, `question`), subject, description, optional affected
  application. The console attaches a snapshot of the state (organisation, billing,
  deployment, data plane, health, recent changes, webhooks, logs, traces).
- Read a ticket and its messages. Messages come from the customer (`you`), the
  support (`sup`), an agent (`agent`) or are internal notes (`note`).
- Reply, resolve and reopen. Status: `open`, `wait` (waiting for the customer), `done`.
- There is no file upload. The only "document" exchanged is the snapshot the console
  attaches on its own; it is stored as the ticket's `context`.

## Configuration

- `SUPPORT_WEBHOOK_URL`: where tickets and messages are sent. Empty means the ERP is
  not connected: tickets are kept and nothing is sent.
- `SUPPORT_WEBHOOK_SECRET`: the shared secret the requests are signed with. Required
  when the URL is set. Never logged, never in git.
- The URL must be https and name a public host. Only tests may relax that.
- The chart takes `support.webhookUrl` and `support.existingSecret` (key
  `webhook-secret`); the secret is created by hand.

## Data

- `support_tickets`: id, reference (`AUT-000123`, from a sequence, unique),
  organisation, requester, scope (`organisation` | `deployment`), deployment,
  category, severity, subject, status, application, context (JSON), hints (JSON),
  created_at, updated_at.
- `support_messages`: id, ticket, author kind (`customer` | `support` | `agent` |
  `note`), author name, body, triage (JSON, optional), created_at. The description a
  customer types is the first message.
- `support_outbox`: id, ticket, message (optional), event, payload (JSON), state
  (`pending` | `sent` | `failed`), attempts, next_attempt_at, last_error, created_at,
  sent_at. Written in the same transaction as the ticket or the message.

## What is sent

One JSON object per event: `{ id, type, created_at, ticket, message? }`.
Types: `ticket.created`, `message.created`, `ticket.status_changed`.

Headers:
- `X-Autharie-Event`: the type.
- `X-Autharie-Delivery`: the outbox id, stable across retries: the ERP deduplicates on it.
- `X-Autharie-Signature`: `t=<unix seconds>,v1=<hex>` where `v1` is the HMAC-SHA256 of
  `<t>.<body>` with the secret.

A 2xx answer is a delivery. Anything else, or no answer, is retried with back-off
(1 min, 5 min, 30 min, 2 h, 12 h), then the event is `failed` after 8 attempts and
stays visible. Events of one ticket are sent in the order they happened.

The request goes through the guarded egress client: https only, public addresses
only, a short timeout, a capped response.

## API (customer, scoped to an organisation)

- `POST /organisations/{id}/support/tickets`
- `GET /organisations/{id}/support/tickets`, `GET .../tickets/{ticket}`
- `POST .../tickets/{ticket}/messages` (reply)
- `POST .../tickets/{ticket}/resolve`, `POST .../tickets/{ticket}/reopen`

Any member of the organisation may open and read the tickets of that organisation.

## Out of scope for now

- Messages written by the ERP's agents flowing back into Autharie (an inbound
  endpoint). The events already carry what it needs to be added.
- File uploads (the console has none).
- The staff view.

## Acceptance

- A1. With no URL configured, a ticket is stored and nothing is sent.
- A2. The URL must be https and public; the secret is required with it.
- A3. Creating a ticket stores the ticket, its first message and an outbox event
  together, or nothing.
- A4. The event is delivered signed; the signature verifies with the secret.
- A5. A failed delivery is retried, with the same delivery id.
- A6. A reply or a status change adds an event, delivered after the ticket's earlier ones.
- A7. A member of another organisation cannot read the ticket.
