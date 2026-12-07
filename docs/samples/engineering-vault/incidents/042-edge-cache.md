---
title: Edge Worker Cache Stampede on PDF Burst
doc_type: incident
id: INC-042
status: RESOLVED
severity: SEV-2
mttd: 4 min
mttr: 21 min
latency_ms: 420
action: Add singleflight cache coalescing and automated burst load test in CI.
tags: [incident, postmortem, edge]
---

# INC-042: Edge Worker Cache Stampede on PDF Burst

Mitigated via stale-while-revalidate and request coalescing.
