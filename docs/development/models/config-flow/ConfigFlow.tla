---- MODULE ConfigFlow ----
EXTENDS Naturals, Sequences

CONSTANTS Verb, Defect
VARIABLE s
ASSUME Verb \in {"apply", "forget"}
ASSUME Defect \in {"None", "SkipPreflight", "WidenCommand", "ExitOnly"}

Modes == {"browse", "terminal", "pipe"}
InvalidBinding == {"directory", "otherKey", "otherRoot", "outsideRoot", "notManaged", "unsafeQuery"}
InvalidInputKinds == InvalidBinding \cup {"noTarget", "allTargets"}
NativeCommand == <<"chezmoi", "--destination", "/dest", Verb>>
FileOptions == IF Verb = "apply" THEN <<"--include=files", "--recursive=false">> ELSE <<>>
ExactCommand == NativeCommand \o FileOptions \o <<"--", "/dest/file">>
End == {"detail", "list", "exit", "refused", "cancelled", "previewOnly", "startFailed"}
Init == s = [pc |-> "select", mode |-> "unset", binding |-> "file",
             previewCommand |-> <<>>, only |-> FALSE,
             launches |-> 0, launchCommand |-> <<>>, launchBinding |-> "none", tty |-> "mo",
             bytes |-> "local", member |-> TRUE, neighbor |-> "intact",
             answer |-> "none", rc |-> "none", reported |-> "none",
             read |-> "none", message |-> "none"]

Select ==
    /\ s.pc = "select"
    /\ \E m \in Modes, p \in BOOLEAN :
          s' = [s EXCEPT !.pc = "selected", !.mode = m, !.only = p]

InvalidInput ==
    /\ s.pc = "select"
    /\ \E b \in InvalidInputKinds : s' = [s EXCEPT !.pc = "refused", !.binding = b]

CancelSelection ==
    /\ s.pc \in {"select", "selected"}
    /\ s' = [s EXCEPT !.pc = "cancelled"]

Preview ==
    /\ s.pc = "selected"
    /\ s' = [s EXCEPT !.pc = "previewed", !.previewCommand = ExactCommand]

PreviewOnly ==
    /\ s.pc = "previewed" /\ s.only
    /\ s' = [s EXCEPT !.pc = "previewOnly"]

ChangeBeforeLaunch ==
    /\ s.pc = "previewed" /\ ~s.only /\ s.binding = "file"
    /\ \E b \in InvalidBinding : s' = [s EXCEPT !.binding = b]

Admit == s.binding = "file" \/ (Defect = "SkipPreflight" /\ s.binding = "directory")

RefuseHandoff ==
    /\ s.pc = "previewed" /\ ~s.only /\ ~Admit
    /\ s' = [s EXCEPT !.pc = "refused"]

StartFailure ==
    /\ s.pc = "previewed" /\ ~s.only /\ Admit
    /\ s' = [s EXCEPT !.pc = "startFailed"]

Handoff ==
    /\ s.pc = "previewed" /\ ~s.only /\ Admit
    /\ \E prompt \in (IF Verb = "forget" THEN {TRUE} ELSE BOOLEAN) :
          s' = [s EXCEPT !.pc = IF prompt THEN "confirm" ELSE "ready", !.launches = @ + 1,
                       !.launchCommand = IF Defect = "WidenCommand" THEN NativeCommand ELSE s.previewCommand,
                       !.launchBinding = s.binding,
                       !.tty = IF s.mode = "pipe" THEN "none" ELSE "native"]

ReplaceAfterLaunch ==
    /\ s.pc \in {"confirm","ready"} /\ s.binding = "file"
    /\ s' = [s EXCEPT !.binding = "directory"]

Commit ==
    /\ (s.pc = "ready" \/ (s.pc = "confirm" /\ s.mode # "pipe"))
    /\ s' = [s EXCEPT !.pc = "committed",
        !.answer = IF Verb = "apply" THEN "overwrite" ELSE "yes",
        !.bytes = IF Verb = "apply" THEN "source" ELSE @,
        !.member = IF Verb = "forget" THEN FALSE ELSE @,
        !.binding = IF Verb = "apply" THEN "file" ELSE @,
        !.neighbor = IF Verb = "apply" /\ s.binding = "directory" THEN "changed" ELSE @]

Decline ==
    /\ s.pc = "confirm" /\ s.mode # "pipe"
    /\ \E a \in {"interrupt", IF Verb = "apply" THEN "skip" ELSE "no"} :
          s' = [s EXCEPT !.pc = "returned", !.answer = a,
                          !.rc = IF a = "interrupt" THEN "signal" ELSE "zero"]

NativeError ==
    /\ s.pc \in {"confirm","ready"}
    /\ s' = [s EXCEPT !.pc = "returned", !.answer = "error", !.rc = "error"]

FinishCommit ==
    /\ s.pc = "committed"
    /\ s' = [s EXCEPT !.pc = "returned", !.rc = "zero"]

LoseResult ==
    /\ s.pc \in {"ready", "confirm", "committed"}
    /\ s' = [s EXCEPT !.pc = "awaitRelease", !.rc = "unknown"]

ChildReleased ==
    /\ s.pc = "awaitRelease"
    /\ s' = [s EXCEPT !.pc = "returned"]

Restore ==
    /\ s.pc = "returned"
    /\ s' = [s EXCEPT !.pc = "readback", !.tty = "mo"]

Fact == IF Verb = "forget"
        THEN IF s.member THEN "managed" ELSE "forgotten"
        ELSE IF s.bytes = "source" THEN "applied" ELSE "unchanged"

Observe ==
    /\ s.pc \in {"readback", "recheck"}
    /\ (Verb = "forget" \/ s.binding = "file")
    /\ s' = [s EXCEPT !.pc = "observed", !.read = Fact,
        !.message = IF Defect = "ExitOnly" /\ Verb = "forget" /\ s.rc = "zero"
                    THEN "forgotten" ELSE Fact]

ReadError ==
    /\ s.pc \in {"readback", "recheck"}
    /\ s' = [s EXCEPT !.pc = IF s.pc = "readback" THEN "unknown" ELSE "unverified",
                      !.read = "error23", !.message = "unverified"]

QueryAgain ==
    /\ s.pc = "unknown"
    /\ s' = [s EXCEPT !.pc = "recheck"]

EndAction ==
    /\ s.pc \in {"observed", "unknown", "unverified"}
    /\ s' = [s EXCEPT !.pc = IF s.mode # "browse" THEN "exit"
                         ELSE IF s.read = "forgotten" THEN "list" ELSE "detail",
                       !.reported = s.rc]

Terminal == s.pc \in End
Stop == Terminal /\ UNCHANGED s
Next == Select \/ InvalidInput \/ CancelSelection \/ Preview \/ PreviewOnly
        \/ ChangeBeforeLaunch \/ RefuseHandoff \/ StartFailure \/ Handoff
        \/ ReplaceAfterLaunch \/ Commit \/ Decline \/ NativeError \/ FinishCommit
        \/ LoseResult \/ ChildReleased \/ Restore \/ Observe \/ ReadError \/ QueryAgain \/ EndAction \/ Stop
Spec == Init /\ [][Next]_s /\ WF_s(Next)

SingleDispatch == s.launches \in 0..1 /\ (s.launches = 1 =>
                  (s.previewCommand # <<>> /\ ~s.only))
ScopedEffect == /\ (s.launches = 1 => (s.launchBinding = "file" /\
                       s.launchCommand = s.previewCommand /\ s.launchCommand = ExactCommand))
                /\ (s.pc = "refused" => s.binding \in InvalidInputKinds)
NoEarlyEffect == (s.launches = 0 \/ s.answer \in {"skip", "no", "interrupt"}) =>
                 (s.bytes = "local" /\ s.member /\ s.neighbor = "intact")
NativeOwnership == IF s.pc \in {"ready","confirm","committed","awaitRelease","returned"}
                   THEN s.tty = (IF s.mode = "pipe" THEN "none" ELSE "native")
                   ELSE s.tty = "mo"
AccurateOutcome == /\ (s.message \in {"applied","unchanged","managed","forgotten"} =>
                       (s.message = s.read /\ s.read = Fact))
                   /\ (s.message \in {"applied","unchanged"} => s.binding = "file")
                   /\ (s.read = "error23" => s.message = "unverified")
                   /\ (s.pc = "list" => Verb = "forget" /\ ~s.member /\ s.read = "forgotten")
ExitFidelity == Terminal /\ s.launches = 1 => s.reported = s.rc
Terminates == <>Terminal
====
