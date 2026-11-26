---- MODULE EncodingChecks ----
EXTENDS Integers, Sequences, FiniteSets
Last(s) == s[Len(s)]
Prefix(s) == SubSeq(s,1,Len(s)-1)
Children == {"P2","P3","P4"}
Bodies == {"CA","CB"}
Dispatch == {"P1","P5"}
Record(k,p,a) == [kind |-> k, parent |-> p, active |-> a]
Root == Record("root","none","root")
RECURSIVE Marker(_)
Marker(s) ==
 IF Len(s)=0 THEN Root ELSE
 LET p == Marker(Prefix(s)) a == Last(s) IN
 CASE p.kind="error" -> p
 [] a \in Bodies -> Record("body",a,a)
 [] a \in Dispatch -> Record("dispatch","none",a)
 [] a="P0" -> IF p.parent="none" THEN Root ELSE Record("body",p.parent,p.parent)
 [] a \in Children /\ p.parent#"none" -> Record("child",p.parent,a)
 [] OTHER -> Record("error","none","error")
Parent(s) ==
 LET selectors == {i \in 1..Len(s) : s[i] \in Bodies \cup Dispatch}
 IN IF selectors={} THEN "none" ELSE
    LET last == s[CHOOSE i \in selectors : \A j \in selectors : i>=j]
    IN IF last \in Bodies THEN last ELSE "none"
MarkerOK(s) ==
 LET err == \E i \in 1..Len(s) : s[i]="bad" \/
            (s[i] \in Children /\ Parent(SubSeq(s,1,i-1))="none")
     p == Marker(s)
 IN IF err THEN p.kind="error" ELSE
    /\ p.parent=Parent(s)
    /\ p.active=(CASE Len(s)=0 -> "root"
                    [] Last(s)="P0" -> IF Parent(s)="none" THEN "root" ELSE Parent(s)
                    [] OTHER -> Last(s))

\* Symbols are decoded count tokens. A zero denotes a malformed/zero run.
RECURSIVE Sum(_)
Sum(s) == IF Len(s)=0 THEN 0 ELSE Last(s)+Sum(Prefix(s))
RleOK(s,invalidHeader) ==
 LET bad == {i \in 1..Len(s) : s[i]=0 \/ Sum(SubSeq(s,1,i))>4}
     limit == IF bad={} THEN Len(s)+1 ELSE CHOOSE i \in bad : \A j \in bad : i<=j
     cursor == [pos |-> 1, total |-> 0, mode |-> IF invalidHeader THEN "invalid" ELSE "read"]
     poll[c \in [pos:1..(Len(s)+1),total:0..4,mode:{"invalid","read","done"}]] ==
        IF c.mode="invalid" THEN [cur |-> [c EXCEPT !.mode="done"], out |-> "error"]
        ELSE IF c.mode="done" \/ c.pos>Len(s)
          THEN [cur |-> [c EXCEPT !.mode="done"], out |-> "end"]
        ELSE IF s[c.pos]=0 \/ c.total+s[c.pos]>4
          THEN [cur |-> [c EXCEPT !.mode="done"], out |-> "error"]
        ELSE [cur |-> [c EXCEPT !.pos=@+1, !.total=@+s[c.pos]], out |-> "run"]
     RECURSIVE polls(_)
     polls(i) == IF i=0 THEN [cur |-> cursor, out |-> "start"]
                 ELSE poll[polls(i-1).cur]
 IN \A i \in 1..(Len(s)+3) :
      polls(i).out=(IF invalidHeader THEN IF i=1 THEN "error" ELSE "end"
                    ELSE IF i<limit THEN "run"
                    ELSE IF i=limit /\ bad#{} THEN "error" ELSE "end")

\* All placements of '=' and all terminal quintets. Non-final alphabet
\* characters cannot affect acceptance except through alphabet membership.
Base32OK(n,pads,digit,alphabetOK) ==
 LET data == (1..n) \ pads
     last == IF data={} THEN 0 ELSE CHOOSE i \in data : \A j \in data : i>=j
     padding == n-last
     residual == (last*5)%8
     expected == CASE last%8=0 -> 0 [] last%8=2 -> 6 [] last%8=4 -> 4
                   [] last%8=5 -> 3 [] last%8=7 -> 1 [] OTHER -> 9
     accept == n%8=0 /\ padding=expected /\ data=1..last /\
               alphabetOK /\ digit % (2^residual)=0
     bytes == (Cardinality(data)*5) \div 8
     encoded == (bytes*8+4) \div 5
     canonical == /\ alphabetOK /\ n=8*((bytes+4) \div 5)
                  /\ data=1..encoded
                  /\ digit % (2^(encoded*5-bytes*8))=0
 IN accept=canonical
====
