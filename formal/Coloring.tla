---- MODULE Coloring ----
EXTENDS Naturals, Sequences, FiniteSets
Nodes == 1..3
Pairs == {<<a,b>> \in Nodes \X Nodes : a<b}
VARIABLES edges, classes, preferred, colors
vars == <<edges,classes,preferred,colors>>
Neighbors(i) == {j \in Nodes : <<i,j>> \in edges \/ <<j,i>> \in edges}
Assigned == {i \in Nodes : colors[i]#0}
Init == /\ edges \in SUBSET Pairs /\ classes \in [Nodes -> {0,1}]
        /\ preferred \in [Nodes -> Nodes] /\ colors=[i \in Nodes |-> 0]
Next == IF Assigned=Nodes THEN UNCHANGED vars ELSE
    \E i \in Nodes \ Assigned :
       LET used == {colors[j] : j \in Neighbors(i)}
           legal == {c \in 1..3 : c \notin used /\
                            \A j \in Assigned : colors[j]=c => classes[j]=classes[i]}
           pref == colors[preferred[i]]
           pick == IF pref \in legal THEN pref ELSE CHOOSE c \in legal : \A d \in legal : c<=d
       IN /\ colors'=[colors EXCEPT ![i]=pick] /\ UNCHANGED <<edges,classes,preferred>>
Correct == \A i,j \in Assigned :
              colors[i]=colors[j] => classes[i]=classes[j] /\ j \notin Neighbors(i)
Spec == Init /\ [][Next]_vars /\ WF_vars(Next)
Terminates == <>(Assigned=Nodes)
====
