---- MODULE CompilerChecks ----
EXTENDS Integers, Sequences, FiniteSets
Last(s) == s[Len(s)]
Prefix(s) == SubSeq(s,1,Len(s)-1)
\* d=0 means default initialization. An explicit initializer writes to global
\* d (including self, earlier and later globals) and returns 1.
RECURSIVE Globals(_, _)
Globals(s, eager) ==
    IF Len(s)=0 THEN [ran |-> FALSE, tape |-> [i \in 1..3 |-> 0]]
    ELSE LET p == Globals(Prefix(s),eager) i == Len(s) d == Last(s)
             cleared == IF eager \/ p.ran THEN [p.tape EXCEPT ![i]=0] ELSE p.tape
         IN [ran |-> p.ran \/ d#0,
             tape |-> IF d=0 THEN cleared ELSE [cleared EXCEPT ![d]=1, ![i]=1]]
GlobalOK(s) == Globals(s,TRUE).tape=Globals(s,FALSE).tape

\* Allocation records keep physical footprints as an independent overlap oracle.
RECURSIVE Banks(_)
Banks(s) ==
 IF Len(s)=0 THEN [pos |-> 0, tail |-> FALSE, used |-> {}, zeros |-> {}, safe |-> TRUE]
 ELSE LET p == Banks(Prefix(s)) op == Last(s) bank == op#"scalar"
          share == op="share" /\ p.tail
          proposal == p.pos - (IF share THEN 1 ELSE 0)
          start == IF ~bank THEN p.pos ELSE IF (proposal % 16) + 4 <= 16 THEN proposal
                   ELSE IF (p.pos % 16) + 4 > 16 THEN p.pos+16-(p.pos%16) ELSE p.pos
          end == start + (IF bank THEN 3 ELSE 0)
          footprint == start..end
          zeros == IF bank THEN {start,end} ELSE {}
      IN [pos |-> end+1, tail |-> bank, used |-> p.used \cup footprint,
          zeros |-> p.zeros \cup zeros,
          safe |-> p.safe /\ start \div 16=end \div 16 /\
                   footprint \cap p.used \subseteq (zeros \cap p.zeros) /\
                   (~share => footprint \cap p.used={})]
BankOK(s) == Banks(s).safe

\* Fixed frontier geometry normalized to strides. A write may set any bit.
\* Each case/portal entry independently supplies the physical origin;
\* consume clears the selected PC bits. Copy needs one clear per copy block.
RECURSIVE Emit(_)
Emit(s) ==
 IF Len(s)=0 THEN [origin |-> "head", physical |-> 0, known |-> FALSE, bit |-> 1,
                   land |-> "body", packet |-> FALSE, pending |-> TRUE, clears |-> 0, copied |-> FALSE]
 ELSE LET p == Emit(Prefix(s)) a == Last(s) IN
 CASE a="case" -> [p EXCEPT !.origin="frontier", !.physical=1, !.known=TRUE,
                            !.bit=0, !.land="body", !.packet=FALSE]
 [] a="portal" -> [p EXCEPT !.origin="head", !.physical=0, !.known=TRUE, !.bit=0]
 [] a="return" -> [p EXCEPT !.land="packet", !.packet=TRUE]
 [] a \in {"write0","write1"} -> [p EXCEPT !.bit=(IF a="write0" THEN 0 ELSE 1), !.known=FALSE]
 [] a="copy" -> [p EXCEPT !.clears=@+(IF p.pending THEN 1 ELSE 0),
                           !.pending=FALSE, !.copied=TRUE]
 [] OTHER -> p
EmitOK(s) == LET p == Emit(s) IN
   /\ (p.known => p.bit=0)
   /\ (p.origin="frontier")=(p.physical=1)
   /\ (p.land="packet")=p.packet
   /\ p.clears=(IF p.copied THEN 1 ELSE 0)
====
