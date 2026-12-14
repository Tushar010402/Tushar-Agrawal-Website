--------------------------- MODULE MCQAuthKeyProp ---------------------------
\* Same finite instance as MCQAuthState plus one attacker-forged token on g1.
EXTENDS QAuthKeyProp
MCInstances == {"i1", "i2"}
MCNonces == {"n1", "n2", "n3"}
MCTokens == {"t1", "t2"}
MCForged == {"f1"}
MCGrants == {"g1", "g2"}
MCTokGrant == [t \in {"t1", "t2", "f1"} |-> IF t = "t2" THEN "g2" ELSE "g1"]
=============================================================================
