---
title: soraneMark 0.5.0 総合ショーケース
lang: ja
description: OSCAL・CSAF・SLSA・Akoma Ntoso・CSVW・JSON-LD・Arazzo・OpenSLO・CloudEvents・A2A・MCP・AI BOM と gov-accessible Lint / AI配信向け出力を検証するサンプル文書。
lint_profile: gov-accessible
llms_summary: soraneMark 0.5.0 で追加された 12 種類の機械可読仕様ブロック、新旧対照表、Kubernetes 構成プレビュー、正規表現図、および社内向け情報マスク記法の実例集。
---

# soraneMark 0.5.0 総合ショーケース

このサンプルは、soraneMark 0.5.0 で追加された機械可読仕様ブロック、正規表現レールロード図、新旧対照表、出し分け構文、および行政向けアクセシビリティ検証プロファイル（`gov-accessible`）への準拠を一つの文書で確認するための構成例です。全体の位置づけは [サンプル一覧](./README.md) を参照してください。

## 1. セキュリティ・法令・オープンデータ仕様（OSCAL / CSAF / SLSA / Akoma Ntoso / CSVW / JSON-LD）

### OSCAL セキュリティベースライン（`oscal preview`）

```oscal preview
catalog:
  uuid: "9d5b1024-3e7b-4f88-9000-111111111111"
  metadata:
    title: Government Security Baseline Catalog
    version: "2.1.0"
    oscal-version: "1.1.2"
    last-modified: "2026-11-15T09:00:00Z"
  groups:
    - id: ac
      title: Access Control
      controls:
        - id: ac-1
          title: Policy and Procedures
          class: SP800-53
          parts:
            - id: ac-1_smt
              name: statement
              prose: Develop, document, and disseminate an access control policy and procedures.
        - id: ac-2
          title: Account Management
          class: SP800-53
          parts:
            - id: ac-2_smt
              name: statement
              prose: Manage system accounts including creation, enabling, modification, and removal.
```

### CSAF 2.0 VEX セキュリティアドバイザリ（`csaf preview`）

```csaf preview
{
  "document": {
    "category": "csaf_vex",
    "csaf_version": "2.0",
    "title": "Civic Gateway Dependency Security Advisory & VEX",
    "aggregate_severity": {
      "text": "High"
    },
    "distribution": {
      "tlp": {
        "label": "WHITE"
      }
    },
    "publisher": {
      "category": "vendor",
      "name": "Sorane Public Engineering",
      "namespace": "https://sorane.dev"
    },
    "tracking": {
      "id": "SORANE-CSAF-2026-0042",
      "status": "final",
      "version": "2",
      "current_release_date": "2026-12-10T08:00:00Z"
    }
  },
  "product_tree": {
    "branches": [
      {
        "category": "vendor",
        "name": "Sorane",
        "branches": [
          {
            "category": "product_version",
            "name": "Gateway 2.4.0",
            "product": {
              "product_id": "CSAFPID-0001",
              "name": "Sorane Civic Gateway 2.4.0",
              "product_identification_helper": {
                "purl": "pkg:cargo/civic-gateway@2.4.0"
              }
            }
          },
          {
            "category": "product_version",
            "name": "Gateway 2.4.1",
            "product": {
              "product_id": "CSAFPID-0002",
              "name": "Sorane Civic Gateway 2.4.1",
              "product_identification_helper": {
                "purl": "pkg:cargo/civic-gateway@2.4.1"
              }
            }
          }
        ]
      }
    ]
  },
  "vulnerabilities": [
    {
      "cve": "CVE-2026-1001",
      "title": "HTTP header smuggling in legacy parser",
      "cwe": {
        "id": "CWE-444",
        "name": "Inconsistent Interpretation of HTTP Requests"
      },
      "scores": [
        {
          "products": ["CSAFPID-0001"],
          "cvss_v3": {
            "version": "3.1",
            "baseScore": 8.6,
            "baseSeverity": "HIGH"
          }
        }
      ],
      "product_status": {
        "known_affected": ["CSAFPID-0001"],
        "fixed": ["CSAFPID-0002"]
      },
      "remediations": [
        {
          "category": "vendor_fix",
          "details": "Upgrade Civic Gateway to 2.4.1 or later."
        }
      ]
    },
    {
      "cve": "CVE-2026-1002",
      "title": "Unused TLS renegotiation module advisory",
      "scores": [
        {
          "products": ["CSAFPID-0002"],
          "cvss_v3": {
            "version": "3.1",
            "baseScore": 5.3,
            "baseSeverity": "MEDIUM"
          }
        }
      ],
      "product_status": {
        "known_not_affected": ["CSAFPID-0002"]
      },
      "flags": [
        {
          "label": "vulnerable_code_not_in_execute_path",
          "product_ids": ["CSAFPID-0002"]
        }
      ]
    }
  ]
}
```

### SLSA Provenance v1（`slsa preview`）

```slsa preview
{
  "_type": "https://in-toto.io/Statement/v1",
  "subject": [
    {
      "name": "pkg:oci/civic-gateway@sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
      "digest": {
        "sha256": "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"
      },
      "annotations": {
        "org": "sorane-dev"
      }
    }
  ],
  "predicateType": "https://slsa.dev/provenance/v1",
  "predicate": {
    "buildDefinition": {
      "buildType": "https://slsa-framework.github.io/github-actions-buildtypes/workflow/v1",
      "externalParameters": {
        "workflow": {
          "ref": "refs/heads/main",
          "path": ".github/workflows/release.yml"
        }
      },
      "resolvedDependencies": [
        {
          "uri": "git+https://github.com/sorane-dev/mark@refs/tags/v0.5.0",
          "digest": {
            "gitCommit": "fe817226d35e630c0b88f1312807a8e0e64e2a00"
          },
          "mediaType": "application/vnd.git+commit"
        }
      ]
    },
    "runDetails": {
      "builder": {
        "id": "https://github.com/actions/runner/github-hosted"
      },
      "metadata": {
        "invocationId": "https://github.com/sorane-dev/mark/actions/runs/50224935278",
        "startedOn": "2026-12-18T04:28:39Z",
        "finishedOn": "2026-12-18T04:33:12Z"
      },
      "byproducts": [
        {
          "name": "sbom.cdx.json",
          "digest": {
            "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
          }
        }
      ]
    }
  }
}
```

### Akoma Ntoso 構造化法令（`akoma-ntoso preview`）

```akoma-ntoso preview
<?xml version="1.0" encoding="UTF-8"?>
<akomaNtoso xmlns="http://docs.oasis-open.org/legaldoc/ns/akn/3.0">
  <act name="publicGeneralAct">
    <meta>
      <identification source="#sorane">
        <FRBRWork>
          <FRBRthis value="/akn/gb/act/2026/14/main"/>
          <FRBRuri value="/akn/gb/act/2026/14"/>
          <FRBRdate date="2026-06-01" name="Generation"/>
          <FRBRauthor href="#parliament"/>
          <FRBRcountry value="gb"/>
          <FRBRnumber value="2026 c. 14"/>
          <FRBRname value="Digital Services Interoperability Act 2026"/>
        </FRBRWork>
      </identification>
    </meta>
    <preface>
      <p><docTitle>Digital Services Interoperability Act 2026</docTitle></p>
      <p><docNumber>2026 Chapter 14</docNumber></p>
    </preface>
    <body>
      <part eId="part_1">
        <num>PART 1</num>
        <heading>Core Interoperability Obligations</heading>
        <article eId="art_1">
          <num>Article 1.</num>
          <heading>Scope and objectives</heading>
          <paragraph eId="art_1__para_1">
            <num>(1)</num>
            <content><p>Public authorities must publish technical specifications in open machine-readable formats.</p></content>
          </paragraph>
        </article>
      </part>
    </body>
  </act>
</akomaNtoso>
```

### CSVW テーブルグループスキーマ（`csvw preview`）

```csvw preview
{
  "@context": [
    "http://www.w3.org/ns/csvw",
    { "@language": "en" }
  ],
  "url": "https://data.example.gov/catalog/csvw.json",
  "dc:title": {
    "en": "Municipal Budget Open Dataset",
    "ja": "自治体予算オープンデータ"
  },
  "tables": [
    {
      "url": "regions.csv",
      "dc:title": "Regions",
      "tableSchema": {
        "columns": [
          {
            "name": "region_code",
            "titles": "Region Code",
            "datatype": { "base": "string", "length": 6 },
            "required": true
          },
          {
            "name": "region_name",
            "titles": { "en": "Region Name", "ja": "地域名" },
            "datatype": "string",
            "required": true
          }
        ],
        "primaryKey": "region_code"
      }
    }
  ]
}
```

### JSON-LD / DCAT データカタログ（`json-ld preview`）

```json-ld preview
{
  "@context": {
    "dcat": "http://www.w3.org/ns/dcat#",
    "dcterms": "http://purl.org/dc/terms/",
    "foaf": "http://xmlns.com/foaf/0.1/",
    "xsd": "http://www.w3.org/2001/XMLSchema#",
    "title": { "@id": "dcterms:title" },
    "issued": { "@id": "dcterms:issued", "@type": "xsd:date" }
  },
  "@graph": [
    {
      "@id": "https://data.example.gov/catalog",
      "@type": "dcat:Catalog",
      "title": {
        "@value": "National Core Data Catalog",
        "@language": "en"
      },
      "dcterms:publisher": {
        "@id": "https://data.example.gov/org/digital-agency",
        "@type": "foaf:Organization",
        "foaf:name": "Digital Standards Agency"
      },
      "dcat:dataset": [
        { "@id": "https://data.example.gov/dataset/transit-gtfs" }
      ]
    },
    {
      "@id": "https://data.example.gov/dataset/transit-gtfs",
      "@type": ["dcat:Dataset", "dcat:Resource"],
      "title": "Public Transit Feed Archive",
      "issued": "2026-10-01",
      "dcat:keyword": ["transit", "gtfs", "open-data"]
    }
  ]
}
```

## 2. API ワークフロー・SLO・クラウド・AI エージェント仕様（Arazzo / OpenSLO / CloudEvents / A2A / MCP / AI BOM）

### Arazzo ワークフロー図・一覧（`arazzo preview`）

```arazzo preview layout=diagram alt="認証から注文確定までの Arazzo ワークフロー遷移図"
arazzo: "1.0.1"
info:
  title: Petstore Order Checkout Workflows
  version: "1.2.0"
  summary: End-to-end cart creation and order confirmation.
sourceDescriptions:
  - name: storeApi
    type: openapi
    url: https://api.example.org/openapi.yaml
workflows:
  - workflowId: createSession
    summary: Authenticate customer and create cart
    steps:
      - stepId: authUser
        description: Obtain bearer token
        operationId: $sourceDescriptions.storeApi.createToken
        successCriteria:
          - condition: $statusCode == 200
        outputs:
          token: $response.body.access_token
      - stepId: createCart
        description: Open active shopping cart
        operationPath: $sourceDescriptions.storeApi#/paths/~1carts/post
        successCriteria:
          - condition: $statusCode == 201
        outputs:
          cartId: $response.body.id
  - workflowId: checkoutOrder
    summary: Confirm order fulfillment
    dependsOn:
      - createSession
    steps:
      - stepId: confirmOrder
        description: Confirm order fulfillment
        operationId: $sourceDescriptions.storeApi.confirmOrder
        successCriteria:
          - condition: $statusCode == 200
        onSuccess:
          - name: finish
            type: end
```

```arazzo preview
arazzo: "1.0.1"
info:
  title: Checkout Workflow Summary Table
  version: "1.2.0"
sourceDescriptions:
  - name: storeApi
    type: openapi
    url: https://api.example.org/openapi.yaml
workflows:
  - workflowId: checkoutOrder
    summary: Finalize order and emit fulfillment event
    steps:
      - stepId: validateCart
        description: Validate inventory before capture
        operationId: $sourceDescriptions.storeApi.validateCart
        successCriteria:
          - condition: $statusCode == 200
      - stepId: confirmOrder
        description: Confirm order fulfillment
        operationId: $sourceDescriptions.storeApi.confirmOrder
        successCriteria:
          - condition: $statusCode == 200
```

### OpenSLO 信頼性目標（`openslo preview`）

```openslo preview
apiVersion: openslo/v1
kind: Service
metadata:
  name: checkout-api
  displayName: Checkout API Service
spec:
  description: Core payment and order confirmation microservice.
---
apiVersion: openslo/v1
kind: SLI
metadata:
  name: checkout-success-ratio
  displayName: Checkout Success Ratio
spec:
  description: Ratio of HTTP 2xx/3xx checkout responses to total requests.
  ratioMetric:
    counter: true
    good:
      metricSource:
        type: Prometheus
        spec:
          query: sum(rate(http_requests_total{service="checkout",code=~"2..|3.."}[5m]))
    total:
      metricSource:
        type: Prometheus
        spec:
          query: sum(rate(http_requests_total{service="checkout"}[5m]))
---
apiVersion: openslo/v1
kind: SLO
metadata:
  name: checkout-availability
  displayName: Checkout Availability
spec:
  service: checkout-api
  indicatorRef: checkout-success-ratio
  budgetingMethod: Occurrences
  timeWindow:
    - duration: 28d
      isRolling: true
  objectives:
    - displayName: Availability 99.9%
      target: 0.999
      value: 1
```

### CloudEvents イベント定義（`cloudevents preview`）

```cloudevents preview
[
  {
    "specversion": "1.0",
    "id": "evt-2026-0001",
    "source": "https://checkout.example.org/orders",
    "type": "org.example.order.created",
    "subject": "order/ord-98412",
    "time": "2026-12-01T09:15:30Z",
    "datacontenttype": "application/json",
    "dataschema": "https://schemas.example.org/events/order-created-v1.json",
    "traceparent": "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
    "partitionkey": "ord-98412",
    "data": {
      "orderId": "ord-98412",
      "currency": "JPY",
      "totalAmount": 12800
    }
  }
]
```

### A2A エージェントカード（`a2a-card preview`）

```a2a-card preview
{
  "name": "Sorane Policy Assistant",
  "description": "Autonomous compliance and technical documentation review agent.",
  "url": "https://agents.example.org/a2a/policy-assistant",
  "version": "1.2.0",
  "protocolVersion": "0.3.0",
  "provider": {
    "organization": "Sorane Platform Team",
    "url": "https://example.org"
  },
  "capabilities": {
    "streaming": true,
    "pushNotifications": false,
    "stateTransitionHistory": true
  },
  "securitySchemes": {
    "oauth2": {
      "type": "oauth2",
      "description": "OAuth 2.1 client credentials flow"
    }
  },
  "defaultInputModes": ["text/plain", "application/json"],
  "defaultOutputModes": ["text/markdown", "application/json"],
  "skills": [
    {
      "id": "review-compliance",
      "name": "Review Compliance Spec",
      "description": "Checks OSCAL, CSAF, and SLSA provenance blocks against release baselines.",
      "tags": ["compliance", "security", "audit"]
    }
  ]
}
```

### MCP ツール・リソース定義（`mcp-tools preview`）

```mcp-tools preview
{
  "server": {
    "name": "sorane-docs-mcp",
    "version": "1.0.0",
    "protocolVersion": "2025-03-26"
  },
  "capabilities": {
    "tools": { "listChanged": true },
    "resources": { "subscribe": true },
    "prompts": { "listChanged": false }
  },
  "tools": [
    {
      "name": "search_docs",
      "description": "Search indexed Markdown sections and headings across the workspace.",
      "annotations": {
        "readOnlyHint": true,
        "idempotentHint": true,
        "destructiveHint": false
      },
      "inputSchema": {
        "type": "object",
        "properties": {
          "query": {
            "type": "string",
            "description": "Full-text or heading query string"
          }
        },
        "required": ["query"]
      }
    }
  ],
  "resources": [
    {
      "uri": "docs://index/llms.txt",
      "name": "Workspace llms.txt Directory",
      "description": "AI navigation manifest generated by sorane-render",
      "mimeType": "text/markdown"
    }
  ]
}
```

### AI BOM / モデルカード（`aibom preview`）

```aibom preview
{
  "bomFormat": "CycloneDX",
  "specVersion": "1.6",
  "serialNumber": "urn:uuid:8e4f7a12-4c91-4d30-9f1a-0123456789ab",
  "version": 1,
  "metadata": {
    "timestamp": "2026-12-01T00:00:00Z",
    "component": {
      "type": "application",
      "name": "sorane-classifier-service",
      "version": "2.1.0",
      "licenses": [
        {
          "license": {
            "id": "Apache-2.0"
          }
        }
      ]
    }
  },
  "components": [
    {
      "type": "machine-learning-model",
      "name": "sorane-doc-classifier",
      "version": "2.1.0",
      "licenses": [
        {
          "license": {
            "id": "Apache-2.0"
          }
        }
      ],
      "modelCard": {
        "modelParameters": {
          "task": "Document Classification",
          "architectureFamily": "Transformer",
          "modelArchitecture": "DeBERTa-v3-small"
        },
        "quantitativeAnalysis": {
          "performanceMetrics": [
            {
              "type": "macro-f1",
              "value": "0.94"
            }
          ]
        },
        "considerations": {
          "technicalLimitations": [
            "Evaluated primarily on English and Japanese technical specifications."
          ],
          "ethicalConsiderations": [
            {
              "name": "Automated Routing Bias",
              "mitigationStrategy": "Human reviewer sign-off required before policy enforcement."
            }
          ]
        }
      }
    }
  ]
}
```

## 3. 新旧対照表・Kubernetes 構成・正規表現レールロード図・出し分け構文

### 新旧対照表（`amendment`）

```amendment
title: 利用規約改定 新旧対照表
items:
  - article: 第1条
    before: 本サービスは月曜から金曜まで利用できる。
    after: 本サービスは年中無休で利用できる。
    note: 24時間受付対応を明記
  - article: 第2条
    before: ""
    after: 緊急保守時は事前通知なく一時停止することがある。
```

### Kubernetes マニフェスト解析（`k8s preview`）

```k8s preview
apiVersion: apps/v1
kind: Deployment
metadata:
  name: gateway-api
  namespace: civic-prod
spec:
  replicas: 2
  template:
    spec:
      containers:
        - name: gateway
          image: ghcr.io/sorane-dev/civic-gateway:2.4.1
          ports:
            - containerPort: 8080
          resources:
            limits:
              cpu: "500m"
              memory: "256Mi"
---
apiVersion: v1
kind: Service
metadata:
  name: gateway-api
  namespace: civic-prod
spec:
  type: ClusterIP
  ports:
    - port: 80
      targetPort: 8080
```

### 正規表現レールロード図（`regex preview`）

```regex preview alt="日付 YYYY-MM-DD 形式の正規表現レールロード図"
/^(?P<year>\d{4})-(?<month>0[1-9]|1[0-2])-(?<day>[0-2]\d|3[01])$/
```

### 配布先別の出し分け（`:::internal-only` / `[redacted: ...]`）

公開配布版でも構造を崩さず閲覧できるよう、機密項目（例: [redacted: 承認担当者名・受付連絡先] ）は配布先に応じて `[REDACTED]` へ自動マスクされます。

:::internal-only
**内部運用メモ**: リリース判定会議での承認後、`sorane-office-app --export ai-md` と `--lint-profile gov-accessible` を実行して成果物をアーカイブします。
:::
