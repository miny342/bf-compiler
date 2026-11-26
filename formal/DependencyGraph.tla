---- MODULE DependencyGraph ----
EXTENDS Naturals, Sequences, FiniteSets
CONSTANT N
Nodes == 1..N
VARIABLES edge, root, stack, mark, value, order, cycle
vars == <<edge, root, stack, mark, value, order, cycle>>
Event(i,k) == [node |-> i, kind |-> k]
RECURSIVE Children(_, _)
Children(i,j) == IF j > N THEN <<>> ELSE
    (IF <<i,j>> \in edge THEN <<Event(j,"enter")>> ELSE <<>>) \o Children(i,j+1)
RECURSIVE Reach(_, _)
Reach(i,k) == IF k=0 THEN {} ELSE
    UNION {{j} \cup Reach(j,k-1) : j \in {x \in Nodes : <<i,x>> \in edge}}
Reachable == {root} \cup Reach(root,N)
HasCycle == \E i \in Reachable : i \in Reach(i,N)
\* An acyclic expression uses node number + all child values, modulo 256.
RECURSIVE Sum(_, _, _)
Sum(i,j,v) == IF j>N THEN i ELSE Sum(i,j+1,v) +
    (IF <<i,j>> \in edge THEN v[j] ELSE 0)
RECURSIVE Eval(_)
Eval(k) == IF k=0 THEN [i \in Nodes |-> 0] ELSE
    [i \in Nodes |-> Sum(i,1,Eval(k-1)) % 256]
Init == /\ edge \in SUBSET (Nodes \X Nodes) /\ root \in Nodes
        /\ stack = <<Event(root,"enter")>> /\ cycle = FALSE /\ order = <<>>
        /\ mark = [i \in Nodes |-> "new"] /\ value = [i \in Nodes |-> 0]
Done == cycle \/ Len(stack)=0
Next == IF Done THEN UNCHANGED vars ELSE
    LET e == Head(stack) i == e.node rest == Tail(stack) IN
    /\ UNCHANGED <<edge,root>>
    /\ CASE e.kind="leave" ->
           /\ stack'=rest /\ mark'=[mark EXCEPT ![i]="done"]
           /\ value'=[value EXCEPT ![i]=Sum(i,1,value) % 256]
           /\ order'=Append(order,i) /\ UNCHANGED cycle
         [] mark[i]="new" ->
           /\ stack'=Children(i,1) \o <<Event(i,"leave")>> \o rest
           /\ mark'=[mark EXCEPT ![i]="busy"] /\ UNCHANGED <<value,order,cycle>>
         [] OTHER -> /\ stack'=rest /\ cycle'=(mark[i]="busy")
                     /\ UNCHANGED <<mark,value,order>>
Correct == /\ (Done => cycle=HasCycle)
           /\ (Done /\ ~cycle =>
                /\ {order[k]: k \in 1..Len(order)} = Reachable
                /\ Len(order)=Cardinality(Reachable)
                /\ \A i \in Reachable : value[i]=Eval(N)[i]
                /\ \A a,b \in 1..Len(order) :
                       <<order[a],order[b]>> \in edge => b<a)
Spec == Init /\ [][Next]_vars /\ WF_vars(Next)
Terminates == <>Done
====
