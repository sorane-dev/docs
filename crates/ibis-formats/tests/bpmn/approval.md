# 申請受付

```bpmn-yaml
# 受付と審査の担当を分ける
process: { id: application, name: 申請受付 }
lanes:
  - { id: intake, name: 受付 }
  - { id: review, name: 審査 }
nodes:
  - { id: received, type: startEvent, lane: intake }
  - { id: check, type: userTask, name: "書類の確認 & 登録", lane: review }
  - { id: complete, type: exclusiveGateway, name: 書類はそろっている？, lane: review, default: return }
  - { id: accepted, type: endEvent, name: 受付完了, lane: review }
  - { id: returned, type: endEvent, name: 差し戻し, lane: intake }
flows:
  - { from: received, to: check }
  - { from: check, to: complete }
  - { from: complete, to: accepted, name: "はい", condition: "missing < 1" }
  - { id: return, from: complete, to: returned, name: "いいえ" }
```
