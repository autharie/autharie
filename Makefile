.PHONY: help build test test-integration bootstrap-auth openapi clean

help: ## Afficher l'aide
	@grep -E '^[a-zA-Z_-]+:.*?## .*$$' $(MAKEFILE_LIST) | sort | awk 'BEGIN {FS = ":.*?## "}; {printf "\033[36m%-20s\033[0m %s\n", $$1, $$2}'

# === Build ===

build: ## Compiler tout le workspace
	cargo build --workspace

test: ## Lancer les tests
	cargo nextest run

test-integration: ## Lancer les tests qui ont besoin d'un vrai Postgres (DATABASE_URL)
	REQUIRE_DATABASE_URL=1 cargo nextest run -p autharie-postgres

# === Contrat avec la console ===

openapi: ## Régénérer openapi.json depuis les handlers
	@./scripts/dump-openapi.sh

# === Identité ===

bootstrap-auth: ## Créer le realm et les clients OIDC dans un Ferriskey local
	@./scripts/bootstrap-ferriskey.sh

# === Cleanup ===

clean: ## Nettoyer les artifacts de build
	cargo clean
