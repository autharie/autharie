output "issuer" {
  description = "AUTH_ISSUER for the control plane and for Herald."
  value       = "${var.ferriskey_url}/realms/${ferriskey_realm.autharie.name}"
}

output "herald_client_id" {
  value = ferriskey_client.herald.client_id
}

# Provider v0.1.0 stores "***" here rather than the generated secret: the API
# masks it in the client response, and the provider records the mask instead of
# reading the dedicated client-secret endpoint. Kept so the output starts
# working the day that is fixed, and `make bootstrap-auth` fetches the real one
# in the meantime.
output "herald_client_secret" {
  description = "Currently masked by a provider bug -- use make bootstrap-auth."
  value       = ferriskey_client.herald.secret
  sensitive   = true
}

output "herald_client_uuid" {
  description = "Used to read the real secret until the provider returns it."
  value       = ferriskey_client.herald.client_uuid
}

output "console_client_id" {
  value = ferriskey_client.console.client_id
}

output "operator_role_id" {
  description = "Grant it with: ferriskey_user_role, or the FerrisKey console."
  value       = ferriskey_role.operator.role_uuid
}

output "operator_client_id" {
  value = ferriskey_client.operator_cli.client_id
}

output "operator_client_uuid" {
  description = "Needed to read the secret from the client-secret endpoint."
  value       = ferriskey_client.operator_cli.client_uuid
}

output "mcp_gateway_client_uuid" {
  description = "Needed to read the secret and to set the exchange policy."
  value       = ferriskey_client.mcp_gateway.client_uuid
}

output "mcp_gateway_role_id" {
  description = "Granted to the gateway's service account by bootstrap-ferriskey.sh."
  value       = ferriskey_role.mcp_gateway.role_uuid
}

output "oncall_bot_client_id" {
  value = ferriskey_client.oncall_bot.client_id
}

output "oncall_bot_client_uuid" {
  description = "Needed to read the secret and to find the service account."
  value       = ferriskey_client.oncall_bot.client_uuid
}

output "oncall_bot_role_id" {
  description = "To grant to the bot's service account, never to a person."
  value       = ferriskey_role.oncall_bot.role_uuid
}
