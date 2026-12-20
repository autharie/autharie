# The realm and OIDC clients Autharie needs, declared rather than created.
#
# This replaces a script that drove the API by hand. The provider is FerrisKey's
# own, so it stays in step with the API, it manages the redirect URIs the script
# never created, and it converges -- which `ferris-ctl realm import` does not:
# that command creates, and returns a 500 on a realm that already exists.
#
# One thing still needs the API: at provider v0.1.0 `ferriskey_client.secret`
# holds "***", the mask the API returns in the client body, so the generated
# secret is read from the client-secret endpoint in scripts/bootstrap-ferriskey.sh.

terraform {
  required_version = ">= 1.5"

  required_providers {
    ferriskey = {
      source  = "ferriskey/ferriskey"
      version = "~> 0.1"
    }
  }
}

# Phase 1 of the provider's bootstrap guide: the password grant against the
# public admin-cli client, using the admin account the instance ships with.
#
# The guide's phase 2 -- a dedicated `terraform-runner` service account with
# scoped roles and its own state -- is what a shared instance should use. This
# configuration is for a local stack that is thrown away, where a second phase
# would be ceremony around an admin password that is already `admin`.
provider "ferriskey" {
  url       = var.ferriskey_url
  realm     = "master"
  client_id = "admin-cli"
  username  = var.admin_username
  password  = var.admin_password
}

resource "ferriskey_realm" "autharie" {
  name = var.realm
}

resource "ferriskey_realm_settings" "autharie" {
  realm = ferriskey_realm.autharie.name

  # Short-lived access tokens are why Herald refreshes rather than holding one:
  # the control plane checks `exp`, so a fixed token dies quietly.
  access_token_lifetime  = 300
  refresh_token_lifetime = 1800

  # Self-registration, so a local stack can be signed into without inviting
  # anyone first.
  #
  # Correct for a throwaway stack whose admin password is `admin`, and wrong
  # for anything shared: on a real instance this is off, and accounts are made
  # with `scripts/invite-user.sh`, which sets a temporary password through
  # `PUT /users/{id}/reset-password`.
  user_registration_enabled = var.allow_self_registration
}

# The web console. Public because a browser cannot keep a secret.
resource "ferriskey_client" "console" {
  realm         = ferriskey_realm.autharie.name
  client_id     = "console"
  name          = "Autharie Console"
  client_type   = "public"
  public_client = true

  direct_access_grants_enabled = true

  redirect_uris = toset(flatten([
    for origin in var.console_origins : [origin, "${origin}/", "${origin}/callback"]
  ]))
}

# Herald authenticates as itself, with no user involved. The control plane
# rejects any caller whose client id does not contain "herald-service", so this
# name is a contract rather than a preference.
resource "ferriskey_client" "herald" {
  realm       = ferriskey_realm.autharie.name
  client_id   = "herald-service"
  name        = "Herald"
  client_type = "confidential"

  public_client                = false
  service_account_enabled      = true
  direct_access_grants_enabled = false
}

# The identity that registers data planes and moves the release catalogue.
#
# Separate from Herald on purpose. Reporting for one data plane and operating
# the installation are different jobs, and a single client would hand every
# data plane the right to reshape the estate it runs in.
resource "ferriskey_client" "operator_cli" {
  realm       = ferriskey_realm.autharie.name
  client_id   = "autharie-operator-cli"
  name        = "Autharie operator CLI"
  client_type = "confidential"

  public_client                = false
  service_account_enabled      = true
  direct_access_grants_enabled = false
}

# Marks an account as operating this installation rather than using it.
#
# Installation-wide, unlike the permissions in `autharie-permission`, which say
# what a member may do inside their own organisation. Only an operator sees the
# data planes every organisation runs on.
resource "ferriskey_role" "operator" {
  realm       = ferriskey_realm.autharie.name
  name        = "autharie-operator"
  description = "Operates the installation: data planes, placement, capacity."
  permissions = []
}

# The MCP gateway's identity. One client does both of the gateway's jobs: it asks
# the realm's decision point whether a tool call is allowed, and it exchanges the
# caller's token for one issued to the API.
#
# What the provider cannot declare at v0.1.0 -- the exchange flag and policy,
# the realm's allowed resources and CIMD switch, the resource owner -- is applied
# by scripts/bootstrap-ferriskey.sh.
resource "ferriskey_client" "mcp_gateway" {
  realm       = ferriskey_realm.autharie.name
  client_id   = "mcp-gateway"
  name        = "Autharie MCP gateway"
  client_type = "confidential"

  public_client                = false
  service_account_enabled      = true
  direct_access_grants_enabled = false
}

# Asking for a decision grants no right to change the policies. Viewing them is
# what makes FerrisKey name the policies behind a decision, which the gateway records.
resource "ferriskey_role" "mcp_gateway" {
  realm       = ferriskey_realm.autharie.name
  name        = "mcp-gateway"
  description = "Asks the realm's decision point whether an agent may call a tool."
  permissions = ["evaluate_authorization", "view_authorization"]
}

# The on-call bot's identity. It reads the event feed and nothing else, and never
# holds the operator role. Its role is granted to the service account by
# bootstrap-ferriskey.sh, as the gateway's is: the provider cannot map a role to
# a service account.
resource "ferriskey_client" "oncall_bot" {
  realm       = ferriskey_realm.autharie.name
  client_id   = "autharie-oncall-bot"
  name        = "Autharie on-call bot"
  client_type = "confidential"

  public_client                = false
  service_account_enabled      = true
  direct_access_grants_enabled = false
}

resource "ferriskey_role" "oncall_bot" {
  realm       = ferriskey_realm.autharie.name
  name        = "autharie-oncall-bot"
  description = "Follows the on-call event feed. Holds no operator right."
  permissions = []
}

# The API as a resource. A token exchange needs its target to be a client of
# the realm, and the API accepts tokens whose audience is `<realm>-realm`, so
# that is the client id. Nothing signs in as it.
resource "ferriskey_client" "api" {
  realm       = ferriskey_realm.autharie.name
  client_id   = "${var.realm}-realm"
  name        = "Autharie API"
  client_type = "confidential"

  public_client                = false
  service_account_enabled      = false
  direct_access_grants_enabled = false
}
