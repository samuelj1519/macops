---- MODULE ClaudeScopes ----
EXTENDS Naturals, Sequences
CONSTANT Scenario
VARIABLE s

Names == {"glm", "kimi", "mi", "zen"}
Root == "/fixture/home"
Install == <<"mise", "aqua:anthropics/claude-code", "global">>
Relative(p) == CASE p = "glm" -> ".claude-glm/settings.json"
                 [] p = "kimi" -> ".claude-kimi/settings.json"
                 [] p = "mi" -> ".claude-mi/settings.json"
                 [] OTHER -> ".claude-zen/settings.json"
Dir(p) == CASE p = "glm" -> "/fixture/home/.claude-glm"
            [] p = "kimi" -> "/fixture/home/.claude-kimi"
            [] p = "mi" -> "/fixture/home/.claude-mi"
            [] OTHER -> "/fixture/home/.claude-zen"
Config(p) == <<"chezmoi", Relative(p), Root>>

\* Listing fixture: three complete profiles and one varying pair of sources.
Managed == {"settings", "treeOnly", "none", "unread"}
Disk == {"yes", "no", "unread"}
M(p) == IF p = "kimi" THEN s.managed ELSE "settings"
D(p) == IF p = "kimi" THEN s.disk ELSE "yes"
ScopeMember(m) == CASE m = "unread" -> "unread" [] m = "none" -> "no" [] OTHER -> "yes"
FileMember(m) == CASE m = "unread" -> "unread" [] m = "settings" -> "yes" [] OTHER -> "no"
Sources(p) == <<ScopeMember(M(p)), FileMember(M(p)), D(p)>>
Found == {p \in Names : ScopeMember(M(p)) = "yes" \/ D(p) = "yes"}

ListInit == \E m \in Managed, d \in Disk :
    s = [pc |-> "query", managed |-> m, disk |-> d, installs |-> {},
         app |-> {}, agent |-> {}, config |-> {}, unread |-> {}]
List ==
    /\ s.pc = "query"
    /\ s' = [s EXCEPT !.pc = "listed", !.installs = {Install},
             !.app = {<<Install, p, Dir(p), Sources(p)>> : p \in Found},
             !.agent = {<<p, Dir(p), Install, Sources(p)>> : p \in Found},
             !.config = {Config(p) : p \in {n \in Names : FileMember(M(n)) = "yes"}},
             !.unread = {src \in {"chezmoi", "disk"} :
                 IF src = "chezmoi" THEN s.managed = "unread" ELSE s.disk = "unread"}]

ViewsAgree == s.pc = "listed" =>
    /\ s.installs = {Install}
    /\ {<<r[3], r[1], r[2], r[4]>> : r \in s.agent} = s.app
    /\ \A r \in s.agent : /\ r[1] \in Names /\ r[2] = Dir(r[1]) /\ r[3] = Install
    /\ \A p \in Names :
        /\ ((\E r \in s.agent : r[1] = p) <=> (M(p) \in {"settings", "treeOnly"} \/ D(p) = "yes"))
        /\ (Config(p) \in s.config <=> M(p) = "settings")
    /\ s.config \subseteq {Config(p) : p \in Names}
EvidenceVisible == s.pc = "listed" =>
    /\ ("chezmoi" \in s.unread <=> s.managed = "unread")
    /\ ("disk" \in s.unread <=> s.disk = "unread")
    /\ \A r \in s.agent :
        LET p == r[1]
            e == r[4]
        IN /\ ((e[1] = "yes") <=> M(p) \in {"settings", "treeOnly"})
           /\ ((e[2] = "yes") <=> M(p) = "settings")
           /\ ((e[1] = "unread") <=> M(p) = "unread")
           /\ ((e[2] = "unread") <=> M(p) = "unread")
           /\ e[3] = D(p)

\* Dispatch fixture: two profiles have the same plugin enabled at user scope.
Plugin == "demo@fixture"
PluginKey(d) == <<"claude-plugin", Plugin, <<d, "user">> >>
InitialTarget == [program |-> "shared-v1", dir |-> Dir("kimi"), identity |-> "original",
                  cwd |-> "/fixture/work", source |-> "both", plugin |-> "enabledUnique"]
Command(t) == [program |-> t.program, configDir |-> t.dir,
               cwd |-> t.cwd,
               argv |-> <<"plugin", "disable", "--scope", "user", Plugin>>]
Usable(t) == /\ t.source \in {"both", "managed", "disk"}
             /\ t.plugin = "enabledUnique"
Changes == {"stable", "onlyManaged", "onlyDisk", "neighbor", "lostScope",
            "ambiguous", "pluginUnread", "otherDir", "replacedDir", "newProgram", "changedCwd"}
Current(c) == CASE c = "onlyManaged" -> [InitialTarget EXCEPT !.source = "managed"]
                [] c = "onlyDisk" -> [InitialTarget EXCEPT !.source = "disk"]
                [] c = "lostScope" -> [InitialTarget EXCEPT !.source = "none"]
                [] c = "ambiguous" -> [InitialTarget EXCEPT !.plugin = "ambiguous"]
                [] c = "pluginUnread" -> [InitialTarget EXCEPT !.plugin = "unread"]
                [] c = "otherDir" -> [InitialTarget EXCEPT !.dir = Dir("mi")]
                [] c = "replacedDir" -> [InitialTarget EXCEPT !.identity = "replacement"]
                [] c = "newProgram" -> [InitialTarget EXCEPT !.program = "shared-v2"]
                [] c = "changedCwd" -> [InitialTarget EXCEPT !.cwd = "/fixture/other-work"]
                [] OTHER -> InitialTarget
Binding(t) == <<Command(t), t.identity, PluginKey(t.dir)>>

WriteInit ==
    s = [pc |-> "selected", preview |-> <<>>, change |-> "stable", writes |-> <<>>,
         neighbor |-> "enabled", status |-> "-", reported |-> "-", effect |-> "-", original |-> TRUE,
         readKey |-> <<>>, observed |-> "-"]
Preview == /\ s.pc = "selected"
           /\ s' = [s EXCEPT !.pc = "shown", !.preview = Binding(InitialTarget)]
PreviewOnly == /\ s.pc = "shown" /\ s' = [s EXCEPT !.pc = "previewOnly"]
BeforeStart == /\ s.pc = "shown"
               /\ \E c \in Changes : s' = [s EXCEPT !.pc = "check", !.change = c,
                   !.neighbor = IF c = "neighbor" THEN "disabled" ELSE @]
Fresh == /\ Usable(Current(s.change)) /\ Binding(Current(s.change)) = s.preview
Refuse == /\ s.pc = "check" /\ ~Fresh /\ s' = [s EXCEPT !.pc = "refused"]
Dispatch == /\ s.pc = "check" /\ Fresh
            /\ s' = [s EXCEPT !.pc = "running",
                     !.writes = Append(@, Binding(Current(s.change)))]

NativeReturns ==
    /\ s.pc = "running"
    /\ \E rc \in {"ok", "failed", "unknown"}, e \in {"enabled", "disabled"}, b \in BOOLEAN :
        s' = [s EXCEPT !.pc = "read", !.status = rc, !.effect = e, !.original = b]
ReadOK ==
    /\ s.pc \in {"read", "again"} /\ s.original
    /\ s' = [s EXCEPT !.pc = "done", !.readKey = s.preview[3],
             !.reported = s.status, !.observed = s.effect]
Unread ==
    /\ s.pc \in {"read", "again"}
    /\ s' = [s EXCEPT !.pc = IF s.pc = "read" THEN "pending" ELSE "done",
             !.readKey = s.preview[3], !.reported = s.status, !.observed = "unverified"]
StopPending == /\ s.pc = "pending" /\ s' = [s EXCEPT !.pc = "done"]
Requery == /\ s.pc = "pending" /\ s' = [s EXCEPT !.pc = "again"]

ExactDispatch ==
    LET started == s.pc \in {"running", "read", "pending", "again", "done"}
        valid == s.change \in {"stable", "onlyManaged", "onlyDisk", "neighbor"}
    IN /\ Len(s.writes) = (IF started THEN 1 ELSE 0)
       /\ (started => /\ valid /\ s.writes[1] = s.preview
                      /\ s.writes[1][1] = Command(InitialTarget)
                      /\ s.writes[1][3] = PluginKey(Dir("kimi")))
       /\ (s.pc = "refused" => ~valid)
       /\ s.neighbor = (IF s.change = "neighbor" THEN "disabled" ELSE "enabled")
SameKeyReadback == s.pc \in {"pending", "again", "done"} =>
    /\ s.readKey = PluginKey(Dir("kimi"))
    /\ s.reported = s.status
    /\ s.observed \in {"unverified", s.effect}
    /\ (~s.original => s.observed = "unverified")

Terminal == s.pc \in {"listed", "refused", "previewOnly", "done"}
Hold == /\ Terminal /\ UNCHANGED s
Init == IF Scenario = "listing" THEN ListInit ELSE WriteInit
Next == List \/ Preview \/ PreviewOnly \/ BeforeStart \/ Refuse \/ Dispatch
        \/ NativeReturns \/ ReadOK \/ Unread \/ StopPending \/ Requery \/ Hold
Spec == Init /\ [][Next]_s /\ WF_s(Next)
Terminates == <>Terminal
====
