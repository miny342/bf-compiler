---- MODULE BoundaryCases ----
EXTENDS Naturals
R == INSTANCE RuntimeChecks
E == INSTANCE EncodingChecks
VARIABLE example
Init == example \in {"base32","countdown"}
Next == UNCHANGED example
Correct ==
 IF example="countdown" THEN
     \A n \in 1..5, g \in 0..255, r \in BOOLEAN : (~r \/ g>0) => R!CountdownOK(n,g,r)
 ELSE \A n \in 0..8 : \A pads \in SUBSET (1..n), digit \in 0..31, valid \in BOOLEAN :
          E!Base32OK(n,pads,digit,valid)
====
