export const title = "第 6 步技能与插件"

const phases = {
  select: "指定对象", badRequest: "拒绝无效范围", shown: "展示预览", previewOnly: "仅预览结束",
  check: "核对当前范围与警告", stale: "预览目标失效", handed: "交给原生命令",
  read: "原生已退出", observed: "展示同键读回", pending: "效果待核验",
  unverified: "保留待核验诊断"
}

export function state({ s }) {
  if (s.pc === "again") {
    return s.result === "unread" || s.result === "replaced" ? "同键重查仍不可核实" : "同键重查取得可读结果"
  }
  return phases[s.pc]
}

export function step(action) {
  return action
}
