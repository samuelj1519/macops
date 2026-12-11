export const title = "配置动作与原生读回"
const phases = {
  select: "选择对象", selected: "已确定对象", previewed: "已显示预览",
  previewOnly: "仅预览结束", refused: "已拒绝", cancelled: "选择已取消",
  startFailed: "启动失败", ready: "原生命令可执行", confirm: "原生等待确认",
  committed: "原生已生效", awaitRelease: "等待原进程释放终端", returned: "原生命令已结束",
  readback: "终端已恢复并开始读回", unknown: "读回失败", recheck: "再次查询",
  unverified: "仍待核验", detail: "回到详情", list: "回到列表", exit: "直达结束"
}
const facts = {applied: "已应用", unchanged: "目标保持原状", managed: "仍受托管", forgotten: "已解除托管"}
export function state({s}) {
  if (s.pc === "observed") return facts[s.message]
  if (s.pc === "previewed" && s.binding !== "file") return "预览后对象发生变化"
  return phases[s.pc]
}
export function step(action, from, to) {
  if (action === "ReplaceAfterLaunch") return "外部进程替换目标路径"
  if (action === "Commit" && to.s.neighbor === "changed") return "chezmoi 写入已替换的路径"
  if (from.s.pc === "confirm" && to.s.pc === "returned") return to.s.answer
  if (from.s.pc === "confirm" && to.s.pc === "committed") return to.s.answer
  if (from.s.pc === "select" && to.s.pc === "refused") return "范围或元数据无效"
  if (from.s.pc === "returned" && to.s.pc === "readback") return "恢复终端"
  return action
}
