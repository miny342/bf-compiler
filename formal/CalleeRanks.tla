---- MODULE CalleeRanks ----
EXTENDS Naturals, Sequences, FiniteSets
Nodes == 1..3
VARIABLES edge, stack, seen, order
vars == <<edge,stack,seen,order>>
Event(i,k) == [id |-> i, kind |-> k]
RECURSIVE Enter(_, _)
Enter(S,j) == IF j>3 THEN <<>> ELSE
      (IF j \in S THEN <<Event(j,"enter")>> ELSE <<>>) \o Enter(S,j+1)
Callees(i) == {j \in Nodes : <<i,j>> \in edge}
Init == /\ edge \in SUBSET (Nodes \X Nodes) /\ stack=Enter(Nodes,1)
        /\ seen={} /\ order = <<>>
Next == IF Len(stack)=0 THEN UNCHANGED vars ELSE
 LET e == Head(stack) i == e.id rest == Tail(stack) IN
 /\ UNCHANGED edge
 /\ CASE e.kind="leave" -> /\ order'=Append(order,i) /\ stack'=rest /\ UNCHANGED seen
      [] i \in seen -> /\ stack'=rest /\ UNCHANGED <<order,seen>>
      [] OTHER -> /\ seen'=seen \cup {i} /\ UNCHANGED order
                  /\ stack'=Enter(Callees(i),1) \o <<Event(i,"leave")>> \o rest
RECURSIVE Reach(_, _)
Reach(i,n) == IF n=0 THEN {} ELSE UNION {{j} \cup Reach(j,n-1) : j \in Callees(i)}
\* Stronger hypothesis kept for reproducing the original counterexample.
TransitiveOrder == Len(stack)=0 =>
    /\ {order[i] : i \in 1..Len(order)}=Nodes /\ Len(order)=3
    /\ \A a,b \in 1..3 : (order[b] \in Reach(order[a],3) /\ order[a] \notin Reach(order[b],3)) => b<a
\* Independent recursive DFS over a list of roots. Each expansion removes
\* one unvisited node, each skip consumes a list entry. Three roots and
\* at most nine edges put a bound of 12 on recursive calls along any path.
RECURSIVE Post(_,_,_)
Post(todo,visited,fuel) ==
 IF Len(todo)=0 THEN [done |-> visited, seq |-> <<>>]
 ELSE IF fuel=0 THEN [done |-> visited, seq |-> <<0>>]
 ELSE LET i == Head(todo) rest == Tail(todo) IN
      IF i \in visited THEN Post(rest,visited,fuel-1)
      ELSE LET children == SelectSeq(<<1,2,3>>, LAMBDA j : j \in Callees(i))
               body == Post(children,visited \cup {i},fuel-1)
               siblings == Post(rest,body.done,fuel-1)
           IN [done |-> siblings.done, seq |-> body.seq \o <<i>> \o siblings.seq]
Correct == Len(stack)=0 =>
    /\ order=Post(<<1,2,3>>,{},12).seq
    /\ {order[i] : i \in 1..Len(order)}=Nodes /\ Len(order)=3
    /\ \A a,b \in 1..3 : (order[b] \in Callees(order[a]) /\ order[a] \notin Reach(order[b],3)) => b<a
Spec == Init /\ [][Next]_vars /\ WF_vars(Next)
Terminates == <>(Len(stack)=0)
====
