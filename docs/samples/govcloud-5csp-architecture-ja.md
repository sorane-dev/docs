---
title: ガバメントクラウド 5CSP マルチクラウド構成・設計書サンプル
description: AWS・Azure・OCI・Google Cloud・さくらインターネットを用いた自治体・行政システム構成と通信要件・IAM 設計のシングルソース原稿
tags: [govcloud, aws, azure, oci, gcp, sakura, architecture]
---

# ガバメントクラウド 5CSP マルチクラウド構成・設計書

本書は、ガバメントクラウド対象 5CSP（AWS / Microsoft Azure / Oracle Cloud Infrastructure / Google Cloud / さくらインターネット）を適材適所で組み合わせた行政システムの設計書サンプルです。  
`soraneDocs` で開くと、**DOCX（設計書）**・**PPTX（構成図スライド）**・**XLSX（通信要件・IAM パラメータシート）** へ同一原稿から変換できます。

## 1. 全体アーキテクチャ（`arch`）

```arch
title: ガバメントクラウド 5CSP 連携アーキテクチャ
direction: lr
zones:
  - id: local-gov
    label: 自治体庁内 / LGWAN
    color: slate
    boundary: lgwan
    cidr: 10.200.0.0/16
    nodes:
      - { id: staff, label: 職員端末, sub: LGWAN 接続系, icon: user }
      - { id: lgwan-gw, label: 閉域網GW, sub: 専用線 / IPsec, icon: auth }
  - id: aws-core
    label: AWS 共通・基幹業務基盤
    color: orange
    boundary: closed
    provider: aws
    region: ap-northeast-1
    cidr: 10.10.0.0/16
    account: acct-gov-core
    nodes:
      - { id: aws-tgw, label: Transit Gateway, sub: Direct Connect 終端, icon: aws:transit-gateway }
      - { id: aws-ecs, label: 申請受付 API, sub: ECS Fargate, icon: aws:ecs }
      - { id: aws-s3, label: 証跡・文書保管, sub: S3 Object Lock, icon: aws:s3 }
  - id: azure-id
    label: Azure 認証・職員基盤
    color: blue
    boundary: closed
    provider: azure
    region: japaneast
    cidr: 10.20.0.0/16
    account: sub-gov-id
    nodes:
      - { id: az-entra, label: Entra ID, sub: SAML / OIDC IdP, icon: azure:entra-id }
      - { id: az-func, label: 連携バッチ, sub: Azure Functions, icon: azure:functions }
  - id: oci-db
    label: OCI 基幹データベース
    color: red
    boundary: closed
    provider: oci
    region: ap-tokyo-1
    cidr: 10.30.0.0/16
    account: cmp-gov-db
    nodes:
      - { id: oci-atp, label: Autonomous DB, sub: 住民・税基幹データ, icon: oci:autonomous-database }
  - id: gcp-analytics
    label: Google Cloud 分析基盤
    color: green
    boundary: closed
    provider: gcp
    region: asia-northeast1
    cidr: 10.40.0.0/16
    account: prj-gov-bi
    nodes:
      - { id: gcp-bq, label: BigQuery, sub: 統計・匿名化データ分析, icon: gcp:bigquery }
  - id: sakura-dr
    label: さくらインターネット DR / 公開ポータル
    color: pink
    boundary: internet
    provider: sakura
    region: is1a
    cidr: 10.50.0.0/16
    account: sakura-gov-portal
    nodes:
      - { id: skr-app, label: 住民ポータル, sub: さくらのクラウド AppRun / サーバ, icon: sakura:cloud-server }
      - { id: skr-obj, label: 静的配布ストレージ, sub: オブジェクトストレージ, icon: sakura:object-storage }
edges:
  - staff -> lgwan-gw: HTTPS
  - lgwan-gw <-> aws-tgw: IPsec / 閉域接続
  - aws-tgw -> aws-ecs: HTTPS:443
  - aws-ecs <-> az-entra: OIDC / SAML
  - aws-ecs -> oci-atp: TLS:1522 (mTLS)
  - aws-ecs -> aws-s3: PutObject
  - aws-ecs --> gcp-bq: 匿名化統計連携
  - az-func --> skr-obj: 公開お知らせ同期
```

## 2. 通信要件・ファイアウォール制御（`fw-rule`）

```fw-rule
title: 閉域網・CSP 間 通信要件一覧
rules:
  - id: FW-001
    src: lgwan-gw
    dst: aws-tgw
    protocol: UDP
    port: 4500
    direction: bidirectional
    network: closed
    encryption: IPsec (IKEv2 / AES-256-GCM)
    action: ALLOW
    purpose: LGWAN 接続系から AWS 共通基盤への閉域トンネル
  - id: FW-002
    src: aws-ecs
    dst: oci-atp
    protocol: TCP
    port: 1522
    direction: outbound
    network: closed
    encryption: TLS 1.3 + mTLS (Oracle Wallet)
    action: ALLOW
    purpose: 申請受付 API から OCI Autonomous Database への業務データ参照・更新
  - id: FW-003
    src: aws-ecs
    dst: az-entra
    protocol: TCP
    port: 443
    direction: outbound
    network: closed
    encryption: TLS 1.3
    action: ALLOW
    purpose: 職員認証トークン検証（OIDC / JWKS 取得）
  - id: FW-004
    src: internet
    dst: skr-app
    protocol: TCP
    port: 443
    direction: inbound
    network: internet
    encryption: TLS 1.3 (WAF 経由)
    action: ALLOW
    purpose: 住民向け公開ポータルへの HTTPS アクセス
```

## 3. IAM / 最小権限マトリクス（`iam-matrix`）

```iam-matrix
title: マルチクラウド最小権限 IAM 設計
roles:
  - role: ecs-intake-task-role
    provider: aws
    principal: ECS Fargate Task (申請受付 API)
    resource: arn:aws:s3:::gov-evidence-bucket/*
    actions: ["s3:PutObject", "s3:GetObject"]
    condition: aws:SourceVpce = vpce-0abc1234
    rationale: 申請添付書類の保存・取得を閉域 VPC エンドポイント経由のみに限定
  - role: gov-db-app-user
    provider: oci
    principal: 申請受付 API (mTLS Client)
    resource: compartment:cmp-gov-db / ATP_PROD
    actions: ["SELECT", "INSERT", "UPDATE"]
    condition: mTLS 証明書フィンガープリント一致
    rationale: DDL 操作（DROP/ALTER）および他スキーマ参照を禁止
  - role: bq-anonymized-writer
    provider: gcp
    principal: sa-etl-exporter@prj-gov-bi.iam.gserviceaccount.com
    resource: projects/prj-gov-bi/datasets/stat_anonymized
    actions: ["bigquery.tables.updateData", "bigquery.jobs.create"]
    condition: Workload Identity Federation
    rationale: 個人情報を含まない統計データセットへの書込のみ許可（長期鍵不使用）
  - role: portal-publisher
    provider: sakura
    principal: API キー（運用 CI 専用）
    resource: bucket:gov-public-portal
    actions: ["object:Put", "object:List"]
    condition: 送信元 IP 制限（管理踏み台のみ）
    rationale: 公開用静的コンテンツのデプロイのみ許可
```

## 4. 可用性・サービスレベル目標（`slo`）

```slo
title: 業務システム SLO / エラーバジェット
items:
  - service: 申請受付 API (AWS)
    sli: 閉域網内 HTTP 2xx/3xx 応答率
    target: 99.95%
    window: 30d
    error_budget: 21.6m / 月
  - service: 基幹データベース (OCI)
    sli: クエリ応答 p99 < 200ms
    target: 99.99%
    window: 30d
    error_budget: 4.3m / 月
  - service: 住民ポータル (さくらインターネット)
    sli: 外形監視 HTTP 200 応答率
    target: 99.9%
    window: 30d
    error_budget: 43.2m / 月
```
