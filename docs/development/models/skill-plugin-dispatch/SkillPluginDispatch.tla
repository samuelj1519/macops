---- MODULE SkillPluginDispatch ----
EXTENDS Naturals, Sequences
CONSTANT Scenario
VARIABLE s

Kinds == {"skillUser", "skillProject", "claudeUser", "claudeProject", "claudeLocal", "codexUser"}
ProjectKinds == {"skillProject", "claudeProject", "claudeLocal"}
Scopes == {"repoA", "repoB", "home", "ordinary"}
Alerts == {"sameName", "correspondingCodex"}
NoKey == <<>>
Key(k, root, config) ==
    CASE k = "skillUser"    -> <<"skills", <<"fixture/pack", "demo">>, "home/.agents/skills">>
      [] k = "skillProject" -> <<"gh-skill", <<"fixture/pack", "skills/demo">>, <<root, ".agents/skills">> >>
      [] k = "codexUser"    -> <<"codex-plugin", "demo@fixture", "codex-home">>
      [] k = "claudeUser"   -> <<"claude-plugin", "demo@fixture", <<config, "user">> >>
      [] OTHER -> <<"claude-plugin", "demo@fixture",
                    <<config, IF k = "claudeLocal" THEN "local" ELSE "project", root>> >>

Resolve(k, root, target) ==
    IF target \in {"outside", "unresolved"} \/ (k \in ProjectKinds /\ root \notin {"repoA", "repoB"})
    THEN NoKey
    ELSE Key(k, root, IF target = "anotherConfig" THEN "mi" ELSE "kimi")

Init ==
    /\ Scenario \in {"scope", "unrelated", "readback"}
    /\ \E k \in (CASE Scenario = "scope" -> Kinds [] Scenario = "unrelated" -> {"skillUser"}
                     [] OTHER -> {"claudeProject"}),
          base \in (IF Scenario = "scope" THEN {"repoA", "home", "ordinary"} ELSE {"repoA"}),
          flags \in (IF Scenario = "unrelated" THEN SUBSET Alerts ELSE {{}}) :
        s = [pc |-> "select", kind |-> k, initialRoot |-> base, root |-> base, target |-> "selected",
             flags |-> flags, shown |-> {}, preview |-> NoKey, writes |-> <<>>,
             result |-> "-", query |-> NoKey, reported |-> "-", effect |-> "-", details |-> <<>>, hints |-> <<>>]

\* Installed/enabled describe one plugin; mode describes a separate ordinary skill.
Own(p) == <<p, "plugins/marketplaces/fixture">>
Baseline(p) == [installed |-> "yes", enabled |-> "yes", mode |-> "auto", market |-> Own(p)]
Neighbor(c) == CASE c = "newInstall"      -> [Baseline("mi") EXCEPT !.installed = "no", !.enabled = "no"]
                 [] c = "newEnable"       -> [Baseline("mi") EXCEPT !.enabled = "no"]
                 [] c = "newOverride"     -> [Baseline("mi") EXCEPT !.mode = "off"]
                 [] c = "unreadOverride"  -> [Baseline("mi") EXCEPT !.mode = "unknown"]
                 [] c = "newMarket"       -> [Baseline("mi") EXCEPT !.market = Own("kimi")]
                 [] c = "unreadMarket"    -> [Baseline("mi") EXCEPT !.market = <<>>]
                 [] OTHER -> Baseline("mi")
Pair(c) == [kimi |-> Baseline("kimi"), mi |-> Neighbor(c)]
Fields == {"installed", "enabled", "mode"}
Details(rows) ==
    [sources |-> rows,
     different |-> {f \in Fields : rows.kimi[f] # "unknown" /\ rows.mi[f] # "unknown"
                                    /\ rows.kimi[f] # rows.mi[f]},
     unknown |-> {f \in Fields : rows.kimi[f] = "unknown" \/ rows.mi[f] = "unknown"},
     unknownMarket |-> {p \in {"kimi","mi"} : rows[p].market = <<>>},
     wrongMarket |-> {p \in {"kimi","mi"} : rows[p].market # <<>> /\ rows[p].market # Own(p)}]

Preview ==
    /\ s.pc = "select"
    /\ LET key == Resolve(s.kind, s.root, s.target)
       IN s' = [s EXCEPT !.pc = IF key = NoKey THEN "badRequest" ELSE "shown",
                         !.preview = key,
                         !.details = IF Scenario = "readback" THEN Details(Pair("baseline")) ELSE @]
StopAtPreview == /\ s.pc = "shown" /\ s' = [s EXCEPT !.pc = "previewOnly"]

BeforeStart ==
    /\ s.pc = "shown"
    /\ \E root \in (IF Scenario = "scope" THEN Scopes ELSE {s.root}) :
       \E target \in (IF Scenario = "scope" /\ root = s.root
                      THEN {"selected", "unresolved", "outside"}
                           \cup (IF s.kind \in {"skillUser", "skillProject"} THEN {"replacedRoot"} ELSE {})
                           \cup (IF s.kind \in {"claudeProject","claudeLocal","claudeUser"}
                                 THEN {"anotherConfig", "replacedConfig"} ELSE {})
                      ELSE {"selected"}),
          flags \in (IF Scenario = "unrelated" THEN SUBSET Alerts ELSE {s.flags}) :
       s' = [s EXCEPT !.pc = "check", !.root = root, !.target = target, !.flags = flags]
DeliverOrRefuse ==
    /\ s.pc = "check"
    /\ LET current == Resolve(s.kind, s.root, s.target)
       IN IF current = NoKey \/ current # s.preview \/ s.target \in {"replacedConfig", "replacedRoot"}
          THEN s' = [s EXCEPT !.pc = "stale"]
          ELSE s' = [s EXCEPT !.pc = "handed", !.writes = Append(@, current)]

\* Same-object readback: representative native exits, observed effects and
\* evidence for a separate next command. The return code does not decide the effect.
ReadableCases == {"ok", "noEffect", "failedApplied", "noStatus", "nextAlreadyDone", "nextUnknown",
                  "newInstall", "newEnable", "newOverride", "newMarket", "unreadOverride", "unreadMarket"}
UnknownCases == {"unread", "replaced"}
Cases == ReadableCases \cup UnknownCases
ExitOf(c) == CASE c = "failedApplied" -> "nonzero" [] c = "noStatus" -> "unknown" [] OTHER -> "zero"
EffectOf(c) == CASE c = "noEffect" -> "unchanged" [] c \in ReadableCases \ {"noEffect"} -> "applied"
                 [] OTHER -> "unknown"
NextNeed(c) == CASE c = "nextAlreadyDone" -> "no" [] c \in ReadableCases \ {"nextAlreadyDone", "nextUnknown"} -> "yes"
                 [] OTHER -> "unknown"
NativeReturns ==
    /\ s.pc = "handed" /\ Scenario = "readback"
    /\ \E c \in Cases : s' = [s EXCEPT !.pc = "read", !.result = c, !.reported = ExitOf(c)]

NextKey == <<"codex-plugin", "demo@fixture", "codex-home">>
HintPair == << <<"mo", NextKey>>, <<"native", NextKey>> >>
ReadOK ==
    /\ s.pc \in {"read", "again"} /\ s.result \in ReadableCases
    /\ LET effect == EffectOf(s.result)
       IN s' = [s EXCEPT !.pc = "observed", !.query = s.preview, !.effect = effect,
                !.details = Details(Pair(s.result)),
                !.hints = IF s.reported = "zero" /\ effect = "applied" /\ NextNeed(s.result) = "yes"
                          THEN HintPair ELSE <<>>]
ReadUnknown ==
    /\ s.pc \in {"read", "again"} /\ s.result \in UnknownCases
    /\ s' = [s EXCEPT !.pc = IF s.pc = "read" THEN "pending" ELSE "unverified",
             !.query = s.preview, !.effect = "unknown", !.details = <<>>, !.hints = <<>>]
Requery ==
    /\ s.pc = "pending"
    /\ \E fresh \in (IF s.result = "replaced" THEN {"replaced"} ELSE Cases) :
        /\ ExitOf(fresh) = s.reported
        /\ s' = [s EXCEPT !.pc = "again", !.result = fresh]
StopPending == /\ s.pc = "pending" /\ s' = [s EXCEPT !.pc = "unverified"]

Terminal == s.pc \in {"badRequest","previewOnly","stale","observed","unverified"}
            \/ (s.pc = "handed" /\ Scenario # "readback")
Hold == /\ Terminal /\ UNCHANGED s
Next == Preview \/ StopAtPreview \/ BeforeStart \/ DeliverOrRefuse \/ NativeReturns
        \/ ReadOK \/ ReadUnknown \/ Requery \/ StopPending \/ Hold
Spec == Init /\ [][Next]_s /\ WF_s(Next)
Terminates == <>Terminal

ScopePreserved ==
    LET badInput == s.kind \in ProjectKinds /\ s.initialRoot \in {"home","ordinary"}
        kept == s.target = "selected" /\ (s.kind \notin ProjectKinds \/ s.root = s.initialRoot)
        started == s.pc \in {"handed","read","pending","again","observed","unverified"}
    IN /\ (s.pc # "select" => ((s.pc = "badRequest") <=> badInput))
       /\ Len(s.writes) = (IF started THEN 1 ELSE 0)
       /\ (s.pc = "stale" => ~kept)
       /\ (started => /\ kept /\ s.writes[1] = s.preview
                     /\ s.writes[1] = Key(s.kind, s.initialRoot, "kimi"))
UnrelatedFactsOnly ==
    /\ s.shown = {}
    /\ (Scenario = "unrelated" => s.pc \notin {"badRequest","stale"})

SameKeyReadback == s.pc \in {"pending","again","observed","unverified"} =>
    /\ s.query = s.writes[1] /\ s.reported = ExitOf(s.result)
    /\ IF s.pc = "observed" THEN /\ s.result \in ReadableCases /\ s.effect = EffectOf(s.result)
                             ELSE /\ s.effect = "unknown" /\ s.details = <<>>
UnreadIsDiagnostic == s.result \in UnknownCases =>
    /\ s.pc # "observed" /\ s.hints = <<>>
    /\ (s.pc \in {"pending","again","unverified"} => (s.effect = "unknown" /\ s.details = <<>>))
FreshComparison == s.pc = "observed" =>
    /\ s.result \in ReadableCases
    /\ s.details.sources = Pair(s.result)
    /\ s.details.different = CASE s.result = "newInstall" -> {"installed","enabled"}
                               [] s.result = "newEnable" -> {"enabled"}
                               [] s.result = "newOverride" -> {"mode"} [] OTHER -> {}
    /\ s.details.unknown = (IF s.result = "unreadOverride" THEN {"mode"} ELSE {})
    /\ s.details.unknownMarket = (IF s.result = "unreadMarket" THEN {"mi"} ELSE {})
    /\ s.details.wrongMarket = (IF s.result = "newMarket" THEN {"mi"} ELSE {})
PairedHint == s.hints = (IF s.pc = "observed" /\ s.reported = "zero" /\ s.effect = "applied"
                            /\ s.result \in ReadableCases \ {"nextAlreadyDone", "nextUnknown"}
                         THEN HintPair ELSE <<>>)
====
