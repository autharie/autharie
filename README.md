<div align="center">

# ⚡ Autharie

**The Modern IAM-as-a-Service Platform**

Deploy, manage, and scale identity and access management instances with ease.

[![Rust](https://img.shields.io/badge/rust-%23000000.svg?style=for-the-badge&logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![PostgreSQL](https://img.shields.io/badge/postgres-%23316192.svg?style=for-the-badge&logo=postgresql&logoColor=white)](https://www.postgresql.org/)

[Features](#-features) • [Quick Start](#-quick-start) • [Architecture](#-architecture) • [Documentation](#-documentation) • [Contributing](#-contributing)

</div>

---

## 🎯 Overview

Autharie is a production-ready platform that simplifies the deployment and management of Identity and Access Management (IAM) solutions. Whether you're running Keycloak, Ferriskey, Authentik, or other IAM providers, Autharie provides a unified interface to manage multiple instances across different environments.

### Why Autharie?

- **🚀 Deploy in Minutes** - Launch IAM instances with a single click
- **📊 Centralized Management** - Monitor and control all your IAM instances from one dashboard
- **🔒 Enterprise-Ready** - Built-in multi-tenancy with organization and role management
- **💾 Automatic Backups** - Never lose your identity data
- **📈 Scalable Architecture** - From startups to enterprises

![architecture](./images/architecture.png)


---

## ✨ Features

### Core Platform

- **Multi-Organization Support** - Manage up to 10 organizations per user
- **Flexible Plans** - Free, Starter, Business, and Enterprise tiers
- **Instance Management** - Deploy, monitor, and control IAM instances
- **Backup & Recovery** - Automated backups with point-in-time recovery
- **Real-time Monitoring** - Track instance health and performance
- **Role-Based Access Control** - Fine-grained permissions (Owner, Admin, Member, Viewer)

### Developer Experience

- **Clean Architecture** - Domain-Driven Design with Hexagonal Architecture
- **Type Safety** - End-to-end type safety with Rust
- **Modern Stack** - Latest technologies and best practices
- **API-First** - RESTful API with comprehensive documentation
- **Extensible** - Plugin system for custom integrations

---

## 🏗️ Architecture

This repository holds the control plane, the API that places deployments and
administers organisations and the fleet, and the data plane that runs them in
each cluster (the operator, Herald and Genesis). The other parts live in their
own repositories: the web console in [autharie/console](https://github.com/autharie/console),
the MCP servers in [autharie/mcp](https://github.com/autharie/mcp) and the
Android client in [autharie/android](https://github.com/autharie/android).

```
autharie/
├── apps/
│   ├── control-plane/        # The control plane binary
│   ├── operator/             # Reconciles identity instances in a cluster
│   ├── herald/               # Claims the control plane's actions for its cluster
│   ├── genesis/              # Carries IAM operations to the deployments
│   └── aegis/
├── libs/
│   ├── autharie-api/         # HTTP API (axum) and its OpenAPI document
│   ├── autharie-core/        # Application services, migrations
│   ├── autharie-domain/      # Domain model
│   ├── autharie-postgres/    # PostgreSQL repositories
│   ├── autharie-crds/        # Kubernetes CRDs
│   ├── autharie-operator-core/
│   ├── herald-core/, genesis-core/, aegis-core/
│   ├── autharie-iggy/        # Message bus between Herald and Genesis
│   └── ...                   # cloud, billing, auth, permission, egress adapters
├── charts/
│   ├── autharie-control-plane/
│   └── autharie-dataplane/
├── k8s/                      # Generated CRDs and examples
├── openapi.json              # The contract with the console
└── Cargo.toml                # Workspace configuration
```

### Technology Stack

#### Backend
- **Rust** - Systems programming language for performance and safety
- **sqlx** - Compile-time verified SQL queries
- **PostgreSQL** - Production-grade relational database
- **Tokio** - Asynchronous runtime
- **thiserror** - Ergonomic error handling

### Design Principles

- **Domain-Driven Design (DDD)** - Rich domain models with business logic
- **Hexagonal Architecture** - Clean separation of domain and infrastructure
- **CQRS Pattern** - Command/Query separation for clarity
- **Repository Pattern** - Abstract data access with trait-based interfaces
- **Type-Safe Queries** - Compile-time SQL verification with sqlx

---

## 🚀 Quick Start

### Prerequisites

- **Rust** 1.75+ ([install](https://rustup.rs/))
- **PostgreSQL** 15+ ([install](https://www.postgresql.org/download/))
- **sqlx-cli** (`cargo install sqlx-cli --no-default-features --features postgres`)

### Installation

1. **Clone the repository**

```bash
git clone https://github.com/yourusername/autharie.git
cd autharie
```

2. **Setup the database**

```bash
# Create database
createdb autharie

# Set database URL
export DATABASE_URL="postgres://username:password@localhost/autharie"

# Run migrations
cd libs/autharie-core
sqlx migrate run
cd ../..
```

3. **Start the backend**

```bash
# Build and run the API server
cargo run -p autharie-api
```

4. **Start the console**

The web console lives in its own repository:
[autharie/console](https://github.com/autharie/console). Follow its README.

---

## 📖 Documentation

### Core Library

- [autharie-core Documentation](./libs/autharie-core/README.md) - Core domain library
- [Architecture Guide](./libs/autharie-core/ARCHITECTURE.md) - DDD/Hexagonal architecture
- [Migration Guide](./libs/autharie-core/migrations/README.md) - Database migrations

### For Developers

- [Claude Code Guide](./CLAUDE.md) - Development workflow and conventions
- [API Documentation](#) - RESTful API reference (coming soon)

### Key Concepts

#### Organizations

Organizations are the top-level entity in Autharie. Each user can own up to 10 active organizations:

```rust
// Create an organization
let command = CreateOrganisationCommand::new(
    OrganisationName::new("Acme Corp")?,
    owner_id,
    Plan::Starter
);

let org = service.create_organisation(command).await?;
```

#### Plans & Limits

| Plan | Instances | Users | Storage |
|------|-----------|-------|---------|
| Free | 1 | 100 | 1 GB |
| Starter | 5 | 250 | 10 GB |
| Business | 20 | 10,000 | 50 GB |
| Enterprise | 100 | Unlimited | 100 GB |

#### Instance Management

Deploy and manage IAM instances across multiple environments:

- **Production** - High-availability deployments
- **Staging** - Pre-production testing
- **Development** - Local development instances

---

## 🛠️ Development

### Running Tests

```bash
# Run all tests
cargo test

# Run core library tests
cargo test -p autharie-core

# Run with coverage
cargo test --all-features
```

### Building for Production

```bash
cargo build --release
```

### Code Quality

```bash
# Format code
cargo fmt

# Lint code
cargo clippy
```

---

## 📊 Project Status

Autharie is currently in **active development**. The core features are functional, but the project is not yet production-ready.

### Completed ✅

- [x] Core domain models (Organisation, User)
- [x] PostgreSQL repository implementation
- [x] Database migrations
- [x] Organisation service with business rules
- [x] Frontend dashboard and navigation
- [x] Instance management UI
- [x] Modern, responsive design

### In Progress 🚧

- [ ] API server implementation
- [ ] Authentication and authorization
- [ ] Instance deployment logic
- [ ] Backup and restore functionality
- [ ] Monitoring and alerting

### Planned 📋

- [ ] Multi-cloud support (AWS, GCP, Azure)
- [ ] Custom domain support
- [ ] API key management
- [ ] Audit logging
- [ ] Webhooks and integrations
- [ ] CLI tool

---

## 🤝 Contributing

We welcome contributions! Please see our contributing guidelines (coming soon).

### Development Workflow

1. Fork the repository
2. Create a feature branch (`git checkout -b feature/amazing-feature`)
3. Commit your changes (`git commit -m 'Add amazing feature'`)
4. Push to the branch (`git push origin feature/amazing-feature`)
5. Open a Pull Request

### Code Style

- **Rust**: Follow the [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/)
- **Commits**: Follow [Conventional Commits](https://www.conventionalcommits.org/)

---

## 📝 License

This project is licensed under the GNU Affero General Public License v3.0 only (AGPL-3.0-only). See the [LICENSE](LICENSE) file for details.

---

## 🙏 Acknowledgments

Built with:

- [Rust](https://www.rust-lang.org/) - The Rust Programming Language
- [sqlx](https://github.com/launchbadge/sqlx) - The Rust SQL Toolkit
- [TanStack](https://tanstack.com/) - High-quality open-source software for web developers
- [Tailwind CSS](https://tailwindcss.com/) - A utility-first CSS framework
- [shadcn/ui](https://ui.shadcn.com/) - Beautifully designed components

---

<div align="center">

**[⬆ back to top](#-autharie)**

Made with ❤️ by [nathaelb](https://github.com/nathaelb)

</div>
