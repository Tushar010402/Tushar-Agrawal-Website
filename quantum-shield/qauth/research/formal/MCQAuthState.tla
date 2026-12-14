--------------------------- MODULE MCQAuthState ---------------------------
\* Finite instance for TLC: two service instances, three proof nonces, two
\* tokens on two grants, refresh generations 0..2.
EXTENDS QAuthState
MCInstances == {"i1", "i2"}
MCNonces == {"n1", "n2", "n3"}
MCTokens == {"t1", "t2"}
MCGrants == {"g1", "g2"}
MCTokGrant == [t \in MCTokens |-> IF t = "t1" THEN "g1" ELSE "g2"]
=============================================================================
