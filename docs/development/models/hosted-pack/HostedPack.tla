---- MODULE HostedPack ----
EXTENDS Naturals
CONSTANT Bug
VARIABLE s

\* Bug \in {"none", "skipSharedRecheck", "trustStaleLock"}
Pcs == {"inspect", "preview", "recheck", "done"}

Init ==
    /\ Bug \in {"none", "skipSharedRecheck", "trustStaleLock"}
    /\ \E lockPresent \in BOOLEAN,
          dirMatchesCtime \in BOOLEAN,
          sharedExists \in BOOLEAN :
        s = [pc |-> "inspect",
             lockPresent |-> lockPresent,
             dirMatchesCtime |-> dirMatchesCtime,
             sharedExists |-> sharedExists,
             neighborIntact |-> TRUE,
             sharedIntact |-> TRUE,
             removedHostDir |-> FALSE,
             writes |-> 0]

Inspect ==
    /\ s.pc = "inspect"
    /\ LET proven == s.lockPresent /\ (s.dirMatchesCtime \/ Bug = "trustStaleLock")
       IN IF ~proven \/ s.sharedExists
          THEN s' = [s EXCEPT !.pc = "done"]
          ELSE s' = [s EXCEPT !.pc = "preview"]

StopAtPreview ==
    /\ s.pc = "preview"
    /\ s' = [s EXCEPT !.pc = "done"]

EnvBeforeLaunch ==
    /\ s.pc = "preview"
    /\ \E sharedNow \in BOOLEAN, ctimeOk \in BOOLEAN :
        /\ (sharedNow => TRUE)
        /\ s' = [s EXCEPT !.pc = "recheck",
                          !.sharedExists = sharedNow,
                          !.dirMatchesCtime = IF s.dirMatchesCtime THEN ctimeOk ELSE FALSE]

RecheckAndDeliver ==
    /\ s.pc = "recheck"
    /\ LET safeShared == ~s.sharedExists \/ Bug = "skipSharedRecheck"
           safeProven == s.lockPresent /\ (s.dirMatchesCtime \/ Bug = "trustStaleLock")
       IN IF safeShared /\ safeProven
          THEN s' = [s EXCEPT !.pc = "done",
                              !.writes = @ + 1,
                              !.removedHostDir = TRUE,
                              !.sharedIntact = ~s.sharedExists]
          ELSE s' = [s EXCEPT !.pc = "done"]

Terminal == s.pc = "done"
Hold == /\ Terminal /\ UNCHANGED s

Next == Inspect \/ StopAtPreview \/ EnvBeforeLaunch \/ RecheckAndDeliver \/ Hold
Spec == Init /\ [][Next]_s /\ WF_s(Next)

ProfileIsolation == s.neighborIntact
NoSharedClobber == s.sharedIntact
NoUnverifiedDelete == s.removedHostDir => (s.lockPresent /\ s.dirMatchesCtime)
SingleDispatch == s.writes <= 1
Terminates == <>Terminal
====
