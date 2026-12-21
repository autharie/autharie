.PHONY: help crds install-crds uninstall-crds verify-crds test test-crds test-integration test-objectstore test-keys test-bus openapi build local-up local-down local-status local-hosts local-hosts-apply local-hosts-remove bootstrap-auth demo demo-down expose expose-down

help: ## Afficher l'aide
	@grep -E '^[a-zA-Z_-]+:.*?## .*$$' $(MAKEFILE_LIST) | sort | awk 'BEGIN {FS = ":.*?## "}; {printf "\033[36m%-20s\033[0m %s\n", $$1, $$2}'

# === Build ===

build: ## Compiler tout le workspace
	cargo build --workspace

test: ## Lancer les tests
	cargo nextest run

test-crds: ## Tester seulement les CRDs
	cargo test -p autharie-crds

# === Contrat avec la console ===

openapi: ## Régénérer openapi.json depuis les handlers
	@./scripts/dump-openapi.sh

# === CRDs ===

crds: ## Générer les CRDs
	@./scripts/generate-crds.sh

install-crds: crds ## Générer et installer les CRDs dans le cluster
	@echo "📦 Installing CRDs in Kubernetes cluster..."
	@kubectl apply -f k8s/crds/
	@echo "✅ CRDs installed successfully"
	@echo ""
	@kubectl get crd | grep autharie.fr

uninstall-crds: ## Désinstaller les CRDs du cluster
	@echo "🗑️  Uninstalling CRDs..."
	@kubectl delete -f k8s/crds/ --ignore-not-found
	@echo "✅ CRDs uninstalled"

verify-crds: ## Vérifier les CRDs installées
	@echo "🔍 Verifying CRDs..."
	@kubectl get crd | grep autharie.fr || echo "❌ No Autharie CRDs found"


# === Démo complète ===

demo: ## Monter tout Autharie en local, prêt à créer un déploiement depuis la console
	@./scripts/demo.sh up

demo-down: ## Tout supprimer : compose, volumes et cluster k3d
	@./scripts/demo.sh down

expose: ## Exposer le control plane et la route de token du realm sur une URL publique (tunnel Cloudflare)
	@./scripts/expose.sh up

expose-down: ## Couper le tunnel et son proxy
	@./scripts/expose.sh down

# === Identité ===

bootstrap-auth: ## Créer le realm et les clients OIDC dans un Ferriskey local
	@./scripts/bootstrap-ferriskey.sh

# === Accès local ===

local-hosts: ## Afficher les lignes /etc/hosts qui rendent les déploiements joignables
	@./scripts/local-hosts.sh print

local-hosts-apply: ## Écrire ces lignes dans /etc/hosts (demande sudo)
	@./scripts/local-hosts.sh apply

local-hosts-remove: ## Les retirer de /etc/hosts (demande sudo)
	@./scripts/local-hosts.sh remove

# === Cluster local ===

local-up: ## Créer le cluster k3d dédié à Autharie et y installer CRDs + CloudNativePG
	@./scripts/local-cluster.sh up

local-down: ## Supprimer le cluster k3d dédié
	@./scripts/local-cluster.sh down

local-status: ## Afficher ce qui est installé sur le cluster local
	@./scripts/local-cluster.sh status

# === Cleanup ===

clean: ## Nettoyer les artifacts de build
	cargo clean
	rm -rf k8s/crds/*.yaml

test-objectstore: ## Lancer les tests qui ont besoin d'un vrai object store
	@test -n "$$OBJECT_STORE_ENDPOINT" || { \
		echo "OBJECT_STORE_ENDPOINT n'est pas défini : les tests se skipperaient en silence."; \
		echo "Voir .env.example — le port doit être celui publié par docker-compose (9800)."; \
		exit 1; \
	}
	cargo test -p autharie-s3 --test object_store
	cargo test -p autharie-s3 --test announcement_images
	cargo test -p autharie-s3 --test portal_images
	cargo test -p autharie-api --test archive_bucket

test-keys: ## Lancer les tests qui ont besoin d'un vrai gestionnaire de clefs
	@test -n "$$KEY_MANAGER_ADDRESS" || { \
		echo "KEY_MANAGER_ADDRESS n'est pas défini : les tests se skipperaient en silence."; \
		echo "Voir .env.example — docker compose up -d openbao, puis http://localhost:8200."; \
		exit 1; \
	}
	cargo test -p autharie-transit --test key_provider
	cargo test -p autharie-api --test wrapping_key

test-bus: ## Lancer les tests qui ont besoin d'un vrai Iggy
	@test -n "$$IGGY_URL" || { \
		echo "IGGY_URL n'est pas défini : les tests se skipperaient en silence."; \
		echo "Voir .env.example — docker compose up -d iggy, puis iggy://autharie:autharie@localhost:8090."; \
		exit 1; \
	}
	cargo test -p autharie-iggy --test broker
	cargo test -p genesis-core --test message_bus
	cargo test -p herald-core --test outcome_inbox

test-integration: ## Lancer les tests qui ont besoin d'un vrai Postgres
	@test -n "$$DATABASE_URL" || { \
		echo "DATABASE_URL n'est pas défini : les tests d'intégration se skipperaient en silence."; \
		echo "Voir .env.example — le port doit être celui publié par docker-compose."; \
		exit 1; \
	}
	cargo test -p autharie-postgres --tests
	cargo test -p autharie-api --tests
