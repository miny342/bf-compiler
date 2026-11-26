---- MODULE Sampling ----
EXTENDS Naturals
VARIABLES main, worker, stop, token, outcome, returned
vars == <<main,worker,stop,token,outcome,returned>>
Init == /\ main="run" /\ worker="check" /\ stop=FALSE /\ token=FALSE
        /\ outcome="pending" /\ returned="pending"
Finish == /\ main="run" /\ outcome' \in {"ok","error"} /\ main'="stop"
          /\ UNCHANGED <<worker,stop,token,returned>>
Stop == /\ main="stop" /\ stop'=TRUE /\ main'="unpark"
        /\ UNCHANGED <<worker,token,outcome,returned>>
Wake == /\ main="unpark" /\ token'=TRUE /\ main'="join"
        /\ UNCHANGED <<worker,stop,outcome,returned>>
Check == /\ worker="check" /\ worker'=IF stop THEN "done" ELSE "park"
         /\ UNCHANGED <<main,stop,token,outcome,returned>>
Poll == /\ worker="park" /\ token /\ worker'="check" /\ token'=FALSE
        /\ UNCHANGED <<main,stop,outcome,returned>>
Timeout == /\ worker="park" /\ ~token /\ worker'="check"
           /\ UNCHANGED <<main,stop,token,outcome,returned>>
Join == /\ main="join" /\ worker="done" /\ main'="returned" /\ returned'=outcome
        /\ UNCHANGED <<worker,stop,token,outcome>>
Next == Finish \/ Stop \/ Wake \/ Check \/ Poll \/ Timeout \/ Join \/ (main="returned" /\ UNCHANGED vars)
Spec == Init /\ [][Next]_vars /\ WF_vars(Finish) /\ WF_vars(Stop) /\ WF_vars(Wake)
             /\ WF_vars(Check) /\ WF_vars(Poll) /\ WF_vars(Join)
Safe == returned#"pending" => worker="done" /\ stop /\ returned=outcome
Terminates == <>(main="returned")
====
