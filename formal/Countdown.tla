---- MODULE Countdown ----
EXTENDS Integers
\* Boundary between descents. Level 1 is the innermost tail. An arbitrary
\* tail may change both pointer and byte; only its resulting guard is read.
VARIABLES depth, remaining, resumed, guard, phase, tail, visits, opens, residual
vars == <<depth,remaining,resumed,guard,phase,tail,visits,opens,residual>>
Init == /\ depth \in 1..3 /\ guard \in 0..4 /\ remaining=depth /\ resumed=FALSE
        /\ phase="descend" /\ tail=0 /\ visits=0 /\ opens=0 /\ residual=0
Descend == /\ phase="descend"
           /\ LET count == IF guard<remaining THEN guard ELSE remaining
                  skipped == remaining-count
              IN /\ tail'=skipped+1 /\ visits'=count /\ residual'=guard-count
                 /\ opens'=count+(IF skipped>0 THEN 1 ELSE 0)-(IF resumed THEN 1 ELSE 0)
           /\ phase'="unwind" /\ UNCHANGED <<depth,remaining,resumed,guard>>
Unwind == /\ phase="unwind" /\ tail<=depth
          /\ \E nextGuard \in 0..4 :
              IF nextGuard=0 THEN
                  /\ tail'=tail+1 /\ UNCHANGED <<remaining,resumed,guard,phase>>
              ELSE /\ phase'="descend" /\ remaining'=tail /\ resumed'=TRUE
                   /\ guard'=nextGuard /\ UNCHANGED tail
          /\ UNCHANGED <<depth,visits,opens,residual>>
Finish == /\ phase="unwind" /\ tail=depth+1 /\ phase'="finished"
          /\ UNCHANGED <<depth,remaining,resumed,guard,tail,visits,opens,residual>>
Next == Descend \/ Unwind \/ Finish \/ (phase="finished" /\ UNCHANGED vars)
\* One bracket at a time, from the outermost level to the leaf.
RECURSIVE Walk(_,_,_)
Walk(n,g,r) ==
 IF n=0 THEN [body |-> 0, checks |-> 0, byte |-> g, firstTail |-> 1]
 ELSE IF g=0 THEN [body |-> 0, checks |-> 1, byte |-> 0, firstTail |-> n+1]
 ELSE LET inner == Walk(n-1,g-1,FALSE) IN
    [body |-> inner.body+1, checks |-> inner.checks+(IF r THEN 0 ELSE 1),
     byte |-> inner.byte, firstTail |-> inner.firstTail]
Oracle == Walk(remaining,guard,resumed)
Safe == /\ remaining \in 1..depth /\ (resumed => guard>0)
        /\ (phase="unwind" => /\ visits=Oracle.body /\ opens=Oracle.checks
                              /\ residual=Oracle.byte /\ tail \in Oracle.firstTail..(depth+1))
\* Check exact first tail on entry, and the resumed level on every backedge.
Edges == [] [(/\ (phase="descend" => tail'=Oracle.firstTail)
             /\ (phase="unwind" /\ phase'="descend" => remaining'=tail))]_vars
Spec == Init /\ [][Next]_vars
====
