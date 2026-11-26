---- MODULE Transitions ----
EXTENDS Integers, Sequences
C == INSTANCE CompilerChecks
R == INSTANCE RuntimeChecks
E == INSTANCE EncodingChecks
VARIABLES suite, history
vars == <<suite,history>>
Cases == {"globals","banks","emit","phase","parse","marker","rle"}
Alphabet(k) ==
 CASE k="globals" -> 0..3
 [] k="banks" -> {"share","private","scalar"}
 [] k="emit" -> {"case","portal","return","write0","write1","copy","move"}
 [] k="phase" -> {"visitA","visitB","reqA","reqB"}
 [] k="parse" -> {"[","]","+"}
 [] k="marker" -> E!Bodies \cup E!Dispatch \cup E!Children \cup {"P0","bad"}
 [] k="rle" -> {0,1,2,4,5}
Bound(k) == CASE k="globals" -> 3 [] k="banks" -> 6 [] k="emit" -> 4
              [] k="phase" -> 5 [] k="parse" -> 6 [] k="marker" -> 4 [] k="rle" -> 4
Init == suite \in Cases /\ history = <<>>
Next == /\ UNCHANGED suite
        /\ IF Len(history)=Bound(suite) THEN UNCHANGED history
           ELSE \E a \in Alphabet(suite) : history'=Append(history,a)
Correct ==
 CASE suite="globals" -> C!GlobalOK(history)
 [] suite="banks" -> C!BankOK(history)
 [] suite="emit" -> C!EmitOK(history)
 [] suite="phase" -> R!PhaseOK(history)
 [] suite="parse" -> R!ParseOK(history)
 [] suite="marker" -> E!MarkerOK(history)
 [] suite="rle" -> \A invalid \in BOOLEAN : E!RleOK(history,invalid)
====
