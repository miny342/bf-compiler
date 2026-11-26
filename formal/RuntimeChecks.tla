---- MODULE RuntimeChecks ----
EXTENDS Integers, Sequences, FiniteSets
Prefix(s) == SubSeq(s,1,Len(s)-1)
Last(s) == s[Len(s)]
Count(s,x) == Cardinality({k \in 1..Len(s) : s[k]=x})
Balance(s) == Count(s,"[")-Count(s,"]")
RECURSIVE Parse(_)
Parse(s) ==
 IF Len(s)=0 THEN [opens |-> <<>>, pairs |-> {}, err |-> 0, size |-> "empty", n |-> 0]
 ELSE LET p == Parse(Prefix(s)) i == Len(s) a == Last(s)
          size == IF p.n=0 THEN "one" ELSE "many"
      IN CASE p.err#0 -> p
         [] a="]" /\ Len(p.opens)=0 -> [p EXCEPT !.err=i]
         [] a="]" -> [p EXCEPT !.opens=Prefix(@), !.pairs=@ \cup {<<Last(p.opens),i>>},
                               !.size=size, !.n=@+1]
         [] a="[" -> [p EXCEPT !.opens=Append(@,i), !.size=size, !.n=@+1]
         [] OTHER -> [p EXCEPT !.size=size, !.n=@+1]
\* FastBlock buffers store instructions inline until the second push. A
\* completed loop contributes exactly one instruction to its parent.
Empty == [kind |-> "empty", body |-> <<>>]
Push(b,word) ==
 CASE b.kind="empty" -> [kind |-> "one", body |-> <<word>>]
 [] b.kind="one" -> [kind |-> "many", body |-> <<b.body[1],word>>]
 [] OTHER -> [kind |-> "many", body |-> Append(b.body,word)]
RECURSIVE Flatten(_)
Flatten(body) == IF Len(body)=0 THEN <<>> ELSE Flatten(Prefix(body)) \o Last(body)
RECURSIVE Blocks(_)
Blocks(s) ==
 IF Len(s)=0 THEN <<Empty>> ELSE
 LET stack == Blocks(Prefix(s)) b == Last(stack) a == Last(s) IN
 CASE a="[" -> Append(stack,Empty)
 [] a="]" -> LET parent == Prefix(stack)
                 loop == <<"[">> \o Flatten(b.body) \o <<"]">>
             IN Append(Prefix(parent),Push(Last(parent),loop))
 [] OTHER -> Append(Prefix(stack),Push(b,<<a>>))
RECURSIVE Text(_)
Text(stack) == IF Len(stack)=1 THEN Flatten(stack[1].body)
               ELSE Text(Prefix(stack)) \o <<"[">> \o Flatten(Last(stack).body)
BlocksOK(consumed) ==
 LET stack == Blocks(consumed)
 IN /\ Text(stack)=consumed
    /\ \A i \in 1..Len(stack) : stack[i].kind=
          (CASE Len(stack[i].body)=0 -> "empty" [] Len(stack[i].body)=1 -> "one" [] OTHER -> "many")

ParseOK(s) ==
 LET p == Parse(s)
     under == {i \in 1..Len(s) : Balance(SubSeq(s,1,i))<0}
     pairs == {<<i,j>> \in (1..p.n) \X (1..p.n) :
         i<j /\ s[i]="[" /\ s[j]="]" /\ Balance(SubSeq(s,i,j))=0 /\
         \A k \in i..(j-1) : Balance(SubSeq(s,i,k))>0}
     unmatched == {i \in 1..p.n : s[i]="[" /\ ~(\E j \in 1..p.n : <<i,j>> \in pairs)}
 IN /\ IF under={} THEN p.err=0 ELSE p.err=CHOOSE i \in under : \A j \in under : i<=j
    /\ BlocksOK(SubSeq(s,1,p.n))
    /\ p.pairs=pairs
    /\ {p.opens[k] : k \in 1..Len(p.opens)}=unmatched
    /\ (unmatched#{} => \A i \in unmatched : p.opens[1]<=i)
    /\ p.size=(CASE p.n=0 -> "empty" [] p.n=1 -> "one" [] OTHER -> "many")

\* Each action is a continuation visit or a request in phase A/B.
Phase(a) == IF a \in {"visitA","reqA"} THEN "A" ELSE "B"
Request(a) == a \in {"reqA","reqB"}
RECURSIVE Metrics(_)
Metrics(s) ==
 IF Len(s)=0 THEN [active |-> "-", prev |-> FALSE, pairs |-> [p \in {"A","B"} |-> 0]]
 ELSE LET m == Metrics(Prefix(s)) a == Last(s) p == Phase(a)
          prev == m.active=p /\ m.prev
      IN [active |-> p, prev |-> prev \/ Request(a),
          pairs |-> [m.pairs EXCEPT ![p]=@+(IF Request(a) /\ prev THEN 1 ELSE 0)]]
PhaseOK(s) == \A p \in {"A","B"} :
    Metrics(s).pairs[p]=Cardinality({j \in 1..Len(s) : Request(s[j]) /\ Phase(s[j])=p /\
        \E i \in 1..(j-1) : Request(s[i]) /\ \A k \in i..j : Phase(s[k])=p})

\* Reference interprets one opening bracket at a time. Re-entry starts
\* immediately after the opening of the outermost resumed loop.
RECURSIVE Slow(_,_,_)
Slow(n,g,resume) ==
 IF n=0 THEN [opens |-> 0, entered |-> 0, guard |-> g]
 ELSE LET more == IF g=0 THEN [opens |-> 0, entered |-> 0, guard |-> 0]
                  ELSE Slow(n-1,g-1,FALSE)
      IN [opens |-> more.opens+(IF resume THEN 0 ELSE 1),
          entered |-> more.entered+(IF g>0 THEN 1 ELSE 0), guard |-> more.guard]
CountdownOK(n,g,r) ==
 LET entered == IF n<g THEN n ELSE g
     opens == entered+(IF entered<n THEN 1 ELSE 0)-(IF r THEN 1 ELSE 0)
 IN Slow(n,g,r)=[opens |-> opens, entered |-> entered, guard |-> g-entered]
====
