---- MODULE MCQAuthState_TTrace_1797233729 ----
EXTENDS Sequences, TLCExt, Toolbox, Naturals, TLC, MCQAuthState

_expression ==
    LET MCQAuthState_TEExpression == INSTANCE MCQAuthState_TEExpression
    IN MCQAuthState_TEExpression!expression
----

_trace ==
    LET MCQAuthState_TETrace == INSTANCE MCQAuthState_TETrace
    IN MCQAuthState_TETrace!trace
----

_inv ==
    ~(
        TLCGet("level") = Len(_TETrace)
        /\
        consumed = ([g1 |-> {}, g2 |-> {}])
        /\
        gen = ([g1 |-> 0, g2 |-> 0])
        /\
        cache = ([i1 |-> {"t1"}, i2 |-> {"t1"}])
        /\
        log = (<<[t |-> "t1", i |-> "i1", mode |-> "full", n |-> "n1", grantActive |-> TRUE, keyGood |-> TRUE], [t |-> "t1", i |-> "i2", mode |-> "full", n |-> "n1", grantActive |-> TRUE, keyGood |-> TRUE]>>)
        /\
        pending = ([i1 |-> <<>>, i2 |-> <<>>])
        /\
        keyOk = (TRUE)
        /\
        active = ([g1 |-> TRUE, g2 |-> TRUE])
        /\
        used = ({"n1"})
        /\
        issued = ({"t1"})
        /\
        reused = ([g1 |-> FALSE, g2 |-> FALSE])
    )
----

_init ==
    /\ pending = _TETrace[1].pending
    /\ gen = _TETrace[1].gen
    /\ consumed = _TETrace[1].consumed
    /\ used = _TETrace[1].used
    /\ active = _TETrace[1].active
    /\ cache = _TETrace[1].cache
    /\ keyOk = _TETrace[1].keyOk
    /\ reused = _TETrace[1].reused
    /\ issued = _TETrace[1].issued
    /\ log = _TETrace[1].log
----

_next ==
    /\ \E i,j \in DOMAIN _TETrace:
        /\ \/ /\ j = i + 1
              /\ i = TLCGet("level")
        /\ pending  = _TETrace[i].pending
        /\ pending' = _TETrace[j].pending
        /\ gen  = _TETrace[i].gen
        /\ gen' = _TETrace[j].gen
        /\ consumed  = _TETrace[i].consumed
        /\ consumed' = _TETrace[j].consumed
        /\ used  = _TETrace[i].used
        /\ used' = _TETrace[j].used
        /\ active  = _TETrace[i].active
        /\ active' = _TETrace[j].active
        /\ cache  = _TETrace[i].cache
        /\ cache' = _TETrace[j].cache
        /\ keyOk  = _TETrace[i].keyOk
        /\ keyOk' = _TETrace[j].keyOk
        /\ reused  = _TETrace[i].reused
        /\ reused' = _TETrace[j].reused
        /\ issued  = _TETrace[i].issued
        /\ issued' = _TETrace[j].issued
        /\ log  = _TETrace[i].log
        /\ log' = _TETrace[j].log

\* Uncomment the ASSUME below to write the states of the error trace
\* to the given file in Json format. Note that you can pass any tuple
\* to `JsonSerialize`. For example, a sub-sequence of _TETrace.
    \* ASSUME
    \*     LET J == INSTANCE Json
    \*         IN J!JsonSerialize("MCQAuthState_TTrace_1797233729.json", _TETrace)

=============================================================================

 Note that you can extract this module `MCQAuthState_TEExpression`
  to a dedicated file to reuse `expression` (the module in the 
  dedicated `MCQAuthState_TEExpression.tla` file takes precedence 
  over the module `MCQAuthState_TEExpression` below).

---- MODULE MCQAuthState_TEExpression ----
EXTENDS Sequences, TLCExt, Toolbox, Naturals, TLC, MCQAuthState

expression == 
    [
        \* To hide variables of the `MCQAuthState` spec from the error trace,
        \* remove the variables below.  The trace will be written in the order
        \* of the fields of this record.
        pending |-> pending
        ,gen |-> gen
        ,consumed |-> consumed
        ,used |-> used
        ,active |-> active
        ,cache |-> cache
        ,keyOk |-> keyOk
        ,reused |-> reused
        ,issued |-> issued
        ,log |-> log
        
        \* Put additional constant-, state-, and action-level expressions here:
        \* ,_stateNumber |-> _TEPosition
        \* ,_pendingUnchanged |-> pending = pending'
        
        \* Format the `pending` variable as Json value.
        \* ,_pendingJson |->
        \*     LET J == INSTANCE Json
        \*     IN J!ToJson(pending)
        
        \* Lastly, you may build expressions over arbitrary sets of states by
        \* leveraging the _TETrace operator.  For example, this is how to
        \* count the number of times a spec variable changed up to the current
        \* state in the trace.
        \* ,_pendingModCount |->
        \*     LET F[s \in DOMAIN _TETrace] ==
        \*         IF s = 1 THEN 0
        \*         ELSE IF _TETrace[s].pending # _TETrace[s-1].pending
        \*             THEN 1 + F[s-1] ELSE F[s-1]
        \*     IN F[_TEPosition - 1]
    ]

=============================================================================



Parsing and semantic processing can take forever if the trace below is long.
 In this case, it is advised to uncomment the module below to deserialize the
 trace from a generated binary file.

\*
\*---- MODULE MCQAuthState_TETrace ----
\*EXTENDS IOUtils, TLC, MCQAuthState
\*
\*trace == IODeserialize("MCQAuthState_TTrace_1797233729.bin", TRUE)
\*
\*=============================================================================
\*

---- MODULE MCQAuthState_TETrace ----
EXTENDS TLC, MCQAuthState

trace == 
    <<
    ([consumed |-> [g1 |-> {}, g2 |-> {}],gen |-> [g1 |-> 0, g2 |-> 0],cache |-> [i1 |-> {}, i2 |-> {}],log |-> <<>>,pending |-> [i1 |-> <<>>, i2 |-> <<>>],keyOk |-> TRUE,active |-> [g1 |-> TRUE, g2 |-> TRUE],used |-> {},issued |-> {},reused |-> [g1 |-> FALSE, g2 |-> FALSE]]),
    ([consumed |-> [g1 |-> {}, g2 |-> {}],gen |-> [g1 |-> 0, g2 |-> 0],cache |-> [i1 |-> {}, i2 |-> {}],log |-> <<>>,pending |-> [i1 |-> <<>>, i2 |-> <<>>],keyOk |-> TRUE,active |-> [g1 |-> TRUE, g2 |-> TRUE],used |-> {},issued |-> {"t1"},reused |-> [g1 |-> FALSE, g2 |-> FALSE]]),
    ([consumed |-> [g1 |-> {}, g2 |-> {}],gen |-> [g1 |-> 0, g2 |-> 0],cache |-> [i1 |-> {}, i2 |-> {}],log |-> <<>>,pending |-> [i1 |-> <<"t1", "n1", "full">>, i2 |-> <<>>],keyOk |-> TRUE,active |-> [g1 |-> TRUE, g2 |-> TRUE],used |-> {},issued |-> {"t1"},reused |-> [g1 |-> FALSE, g2 |-> FALSE]]),
    ([consumed |-> [g1 |-> {}, g2 |-> {}],gen |-> [g1 |-> 0, g2 |-> 0],cache |-> [i1 |-> {}, i2 |-> {}],log |-> <<>>,pending |-> [i1 |-> <<"t1", "n1", "full">>, i2 |-> <<"t1", "n1", "full">>],keyOk |-> TRUE,active |-> [g1 |-> TRUE, g2 |-> TRUE],used |-> {},issued |-> {"t1"},reused |-> [g1 |-> FALSE, g2 |-> FALSE]]),
    ([consumed |-> [g1 |-> {}, g2 |-> {}],gen |-> [g1 |-> 0, g2 |-> 0],cache |-> [i1 |-> {"t1"}, i2 |-> {}],log |-> <<[t |-> "t1", i |-> "i1", mode |-> "full", n |-> "n1", grantActive |-> TRUE, keyGood |-> TRUE]>>,pending |-> [i1 |-> <<>>, i2 |-> <<"t1", "n1", "full">>],keyOk |-> TRUE,active |-> [g1 |-> TRUE, g2 |-> TRUE],used |-> {"n1"},issued |-> {"t1"},reused |-> [g1 |-> FALSE, g2 |-> FALSE]]),
    ([consumed |-> [g1 |-> {}, g2 |-> {}],gen |-> [g1 |-> 0, g2 |-> 0],cache |-> [i1 |-> {"t1"}, i2 |-> {"t1"}],log |-> <<[t |-> "t1", i |-> "i1", mode |-> "full", n |-> "n1", grantActive |-> TRUE, keyGood |-> TRUE], [t |-> "t1", i |-> "i2", mode |-> "full", n |-> "n1", grantActive |-> TRUE, keyGood |-> TRUE]>>,pending |-> [i1 |-> <<>>, i2 |-> <<>>],keyOk |-> TRUE,active |-> [g1 |-> TRUE, g2 |-> TRUE],used |-> {"n1"},issued |-> {"t1"},reused |-> [g1 |-> FALSE, g2 |-> FALSE]])
    >>
----


=============================================================================

---- CONFIG MCQAuthState_TTrace_1797233729 ----
CONSTANTS
    Instances <- MCInstances
    Nonces <- MCNonces
    Tokens <- MCTokens
    Grants <- MCGrants
    TokGrant <- MCTokGrant
    MaxGen = 2
    Atomic = FALSE
    CheckKeyOnHit = TRUE

INVARIANT
    _inv

CHECK_DEADLOCK
    \* CHECK_DEADLOCK off because of PROPERTY or INVARIANT above.
    FALSE

INIT
    _init

NEXT
    _next

CONSTANT
    _TETrace <- _trace

ALIAS
    _expression
=============================================================================
\* Generated on Mon Dec 14 13:05:30 IST 2026