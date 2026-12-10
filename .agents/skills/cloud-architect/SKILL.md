---
name: cloud-architect
description: Author and validate multi-cloud (AWS, Azure, OCI, Google Cloud, Sakura Internet, Cloudflare, Kubernetes) architecture diagrams, network/firewall matrices, IAM matrices, and IaC/SARIF-derived design docs in soraneDocs Markdown. Use when generating or reviewing cloud architecture diagrams (`arch`/`c4`), `fw-rule`, `iam-matrix`, or converting `.tf`/`tfplan.json`/`.sarif` into DOCX/PPTX/XLSX deliverables.
---
# Multi-Cloud Architecture & Design Workflow

Use this skill to turn requirements, Terraform (`.tf`, `.tfvars`, `tfplan.json`), or SARIF (`.sarif`) inputs into a single-source soraneDocs Markdown manuscript that exports cleanly to **DOCX** (design spec), **PPTX** (architecture deck), and **XLSX** (parameter/finding sheets).

See [CSP icon packs](../../../docs/csp-icon-packs-ja.md) and [the 5-CSP sample](../../../docs/samples/govcloud-5csp-architecture-ja.md) for full syntax and examples.

## 1. Prefer YAML `arch` over raw Mermaid for Cloud Diagrams

- Use ```` ```arch ```` (or ```` ```c4 ````) instead of complex Mermaid flowcharts when drawing multi-zone cloud topologies. YAML `zones` / `nodes` / `edges` are easier to diff, less error-prone, and render as native editable PowerPoint shapes (PPTX) + structured tables (DOCX).
- Always qualify CSP services with the CSP icon taxonomy:
  - `aws:<service>` (e.g. `aws:transit-gateway`, `aws:ecs`, `aws:s3`)
  - `azure:<service>` (e.g. `azure:entra-id`, `azure:functions`)
  - `oci:<service>` (e.g. `oci:vcn`, `oci:autonomous-database`)
  - `gcp:<service>` (e.g. `gcp:bigquery`, `gcp:cloud-run`)
  - `sakura:<service>` (e.g. `sakura:cloud-server`, `sakura:object-storage`)
  - `cf:<service>` / `k8s:<service>` (for Cloudflare / Kubernetes)
- Annotate each `zone` with network/account boundary metadata when known:
  - `boundary`: `internet` | `closed` | `lgwan` | `mgmt` | `dmz`
  - `provider`: `aws` | `azure` | `oci` | `gcp` | `sakura`
  - `region`: e.g. `ap-northeast-1`, `japaneast`, `ap-tokyo-1`, `asia-northeast1`, `is1a`
  - `cidr`: e.g. `10.10.0.0/16`
  - `account`: Account / Subscription / Compartment / Project ID (redact or use placeholder IDs before external sharing)

## 2. Generate the 3-Piece Cloud Design Set Together

When designing or reviewing a cloud system, keep these blocks together in one Markdown document:

1. **Architecture (`arch`)**: Zones, nodes, and edges (`->`, `<->`, `-->`).
2. **Communication Matrix (`fw-rule` / `network-matrix`)**: `id`, `src`, `dst`, `protocol`, `port`, `direction`, `network` (`closed` / `internet`), `encryption` (`TLS 1.3`, `IPsec`, `mTLS`), `action`, `purpose`.
3. **Least-Privilege IAM (`iam-matrix`)**: `role`, `provider`, `principal`, `resource`, `actions`, `condition`, `rationale`.
4. **Availability (`slo`) & Threats (`stride`)**: Add when SLA/RPO/RTO or security review is in scope.

### Code-to-Diagram from `.tf` / `tfplan.json` / `.sarif`
- When `.tf` / `.tfvars` / `tfplan.json` files are provided, map `provider` / `resource` / `module` blocks directly to `arch` zones/nodes, security group / NSG / firewall rules to `fw-rule`, and IAM roles/policies to `iam-matrix`.
- When `.sarif` or `tfplan.json` contains warnings (`0.0.0.0/0`, `delete`/`replace` actions, or `error`-level findings), surface them explicitly in `finding` / `stride` or callouts.

## 3. PPTX Layout Guardrails & Verification Loop

1. **Keep each `arch` slide readable**: Aim for **2–4 zones** per diagram and **2–5 nodes** per zone. Keep edge labels concise (e.g., `HTTPS:443`, `IPsec`, `mTLS:1522`).
2. **Split large topologies with `focus_zone` or `tour:`**: For 5+ zones, create an overview slide plus per-zone zoom slides (`focus_zone: <zone_id>`) or use `tour:` / `trace:` in Marp (`marp: true`).
3. **Cross-check consistency before finishing**:
   - Every cross-zone edge in `arch` should have a corresponding `fw-rule` entry.
   - No `0.0.0.0/0` inbound rule should target `closed` or `lgwan` zones.
   - Run `app_get_spec_diagnostics` for specification checks, and for PPTX decks run `--export ai-json` to verify zero `out_of_bounds`, `shape_overlap`, or `text_overflow` diagnostics.
