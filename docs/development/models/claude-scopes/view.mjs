export const title = "Claude Code 配置范围"

const phases = {
  query: "读取范围来源", listed: "三个入口呈现",
  selected: "已选范围", shown: "显示原生预览", check: "启动前重查",
  refused: "范围或动作失效", previewOnly: "仅预览结束", running: "单次原生交付",
  read: "原生结束，读回原键", pending: "效果待核验", again: "仅重查原键", done: "呈现结果"
}

export function state({ s }) {
  return phases[s.pc]
}

export function step(action) {
  return action
}
