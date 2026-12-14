---- MODULE MCQAuthKeyProp_TTrace_1797237588 ----
EXTENDS Sequences, TLCExt, Toolbox, Naturals, TLC, MCQAuthKeyProp

_expression ==
    LET MCQAuthKeyProp_TEExpression == INSTANCE MCQAuthKeyProp_TEExpression
    IN MCQAuthKeyProp_TEExpression!expression
----

_trace ==
    LET MCQAuthKeyProp_TETrace == INSTANCE MCQAuthKeyProp_TETrace
    IN MCQAuthKeyProp_TETrace!trace
----

_inv ==
    ~(
        TLCGet("level") = Len(_TETrace)
        /\
        consumed = ([g1 |-> {}, g2 |-> {}])
        /\
        gen = ([g1 |-> 0, g2 |-> 0])
        /\
        cache = ([i1 |-> {"t2"}, i2 |-> {}])
        /\
        log = (<<[t |-> "t2", i |-> "i1", mode |-> "full", n |-> "n1", grantActive |-> FALSE, keyGood |-> TRUE, stale |-> FALSE]>>)
        /\
        ring = ([i1 |-> TRUE, i2 |-> TRUE])
        /\
        pending = ([i1 |-> <<>>, i2 |-> <<>>])
        /\
        keyOk = (TRUE)
        /\
        active = ([g1 |-> TRUE, g2 |-> FALSE])
        /\
        used = ({"n1"})
        /\
        issued = ({"t2"})
        /\
        issuerRing = (TRUE)
        /\
        reused = ([g1 |-> FALSE, g2 |-> FALSE])
    )
----

_init ==
    /\ active = _TETrace[1].active
    /\ issuerRing = _TETrace[1].issuerRing
    /\ log = _TETrace[1].log
    /\ consumed = _TETrace[1].consumed
    /\ issued = _TETrace[1].issued
    /\ pending = _TETrace[1].pending
    /\ keyOk = _TETrace[1].keyOk
    /\ used = _TETrace[1].used
    /\ reused = _TETrace[1].reused
    /\ gen = _TETrace[1].gen
    /\ ring = _TETrace[1].ring
    /\ cache = _TETrace[1].cache
----

_next ==
    /\ \E i,j \in DOMAIN _TETrace:
        /\ \/ /\ j = i + 1
              /\ i = TLCGet("level")
        /\ active  = _TETrace[i].active
        /\ active' = _TETrace[j].active
        /\ issuerRing  = _TETrace[i].issuerRing
        /\ issuerRing' = _TETrace[j].issuerRing
        /\ log  = _TETrace[i].log
        /\ log' = _TETrace[j].log
        /\ consumed  = _TETrace[i].consumed
        /\ consumed' = _TETrace[j].consumed
        /\ issued  = _TETrace[i].issued
        /\ issued' = _TETrace[j].issued
        /\ pending  = _TETrace[i].pending
        /\ pending' = _TETrace[j].pending
        /\ keyOk  = _TETrace[i].keyOk
        /\ keyOk' = _TETrace[j].keyOk
        /\ used  = _TETrace[i].used
        /\ used' = _TETrace[j].used
        /\ reused  = _TETrace[i].reused
        /\ reused' = _TETrace[j].reused
        /\ gen  = _TETrace[i].gen
        /\ gen' = _TETrace[j].gen
        /\ ring  = _TETrace[i].ring
        /\ ring' = _TETrace[j].ring
        /\ cache  = _TETrace[i].cache
        /\ cache' = _TETrace[j].cache

\* Uncomment the ASSUME below to write the states of the error trace
\* to the given file in Json format. Note that you can pass any tuple
\* to `JsonSerialize`. For example, a sub-sequence of _TETrace.
    \* ASSUME
    \*     LET J == INSTANCE Json
    \*         IN J!JsonSerialize("MCQAuthKeyProp_TTrace_1797237588.json", _TETrace)

=============================================================================

 Note that you can extract this module `MCQAuthKeyProp_TEExpression`
  to a dedicated file to reuse `expression` (the module in the 
  dedicated `MCQAuthKeyProp_TEExpression.tla` file takes precedence 
  over the module `MCQAuthKeyProp_TEExpression` below).

---- MODULE MCQAuthKeyProp_TEExpression ----
EXTENDS Sequences, TLCExt, Toolbox, Naturals, TLC, MCQAuthKeyProp

expression == 
    [
        \* To hide variables of the `MCQAuthKeyProp` spec from the error trace,
        \* remove the variables below.  The trace will be written in the order
        \* of the fields of this record.
        active |-> active
        ,issuerRing |-> issuerRing
        ,log |-> log
        ,consumed |-> consumed
        ,issued |-> issued
        ,pending |-> pending
        ,keyOk |-> keyOk
        ,used |-> used
        ,reused |-> reused
        ,gen |-> gen
        ,ring |-> ring
        ,cache |-> cache
        
        \* Put additional constant-, state-, and action-level expressions here:
        \* ,_stateNumber |-> _TEPosition
        \* ,_activeUnchanged |-> active = active'
        
        \* Format the `active` variable as Json value.
        \* ,_activeJson |->
        \*     LET J == INSTANCE Json
        \*     IN J!ToJson(active)
        
        \* Lastly, you may build expressions over arbitrary sets of states by
        \* leveraging the _TETrace operator.  For example, this is how to
        \* count the number of times a spec variable changed up to the current
        \* state in the trace.
        \* ,_activeModCount |->
        \*     LET F[s \in DOMAIN _TETrace] ==
        \*         IF s = 1 THEN 0
        \*         ELSE IF _TETrace[s].active # _TETrace[s-1].active
        \*             THEN 1 + F[s-1] ELSE F[s-1]
        \*     IN F[_TEPosition - 1]
    ]

=============================================================================



Parsing and semantic processing can take forever if the trace below is long.
 In this case, it is advised to uncomment the module below to deserialize the
 trace from a generated binary file.

\*
\*---- MODULE MCQAuthKeyProp_TETrace ----
\*EXTENDS IOUtils, TLC, MCQAuthKeyProp
\*
\*trace == IODeserialize("MCQAuthKeyProp_TTrace_1797237588.bin", TRUE)
\*
\*=============================================================================
\*

---- MODULE MCQAuthKeyProp_TETrace ----
EXTENDS TLC, MCQAuthKeyProp

trace == 
    <<
    ([consumed |-> [g1 |-> {}, g2 |-> {}],gen |-> [g1 |-> 0, g2 |-> 0],cache |-> [i1 |-> {}, i2 |-> {}],log |-> <<>>,ring |-> [i1 |-> TRUE, i2 |-> TRUE],pending |-> [i1 |-> <<>>, i2 |-> <<>>],keyOk |-> TRUE,active |-> [g1 |-> TRUE, g2 |-> TRUE],used |-> {},issued |-> {},issuerRing |-> TRUE,reused |-> [g1 |-> FALSE, g2 |-> FALSE]]),
    ([consumed |-> [g1 |-> {}, g2 |-> {}],gen |-> [g1 |-> 0, g2 |-> 0],cache |-> [i1 |-> {}, i2 |-> {}],log |-> <<>>,ring |-> [i1 |-> TRUE, i2 |-> TRUE],pending |-> [i1 |-> <<>>, i2 |-> <<>>],keyOk |-> TRUE,active |-> [g1 |-> TRUE, g2 |-> TRUE],used |-> {},issued |-> {"t2"},issuerRing |-> TRUE,reused |-> [g1 |-> FALSE, g2 |-> FALSE]]),
    ([consumed |-> [g1 |-> {}, g2 |-> {}],gen |-> [g1 |-> 0, g2 |-> 0],cache |-> [i1 |-> {}, i2 |-> {}],log |-> <<>>,ring |-> [i1 |-> TRUE, i2 |-> TRUE],pending |-> [i1 |-> <<"t2", "n1", "full">>, i2 |-> <<>>],keyOk |-> TRUE,active |-> [g1 |-> TRUE, g2 |-> TRUE],used |-> {},issued |-> {"t2"},issuerRing |-> TRUE,reused |-> [g1 |-> FALSE, g2 |-> FALSE]]),
    ([consumed |-> [g1 |-> {}, g2 |-> {}],gen |-> [g1 |-> 0, g2 |-> 0],cache |-> [i1 |-> {}, i2 |-> {}],log |-> <<>>,ring |-> [i1 |-> TRUE, i2 |-> TRUE],pending |-> [i1 |-> <<"t2", "n1", "full">>, i2 |-> <<>>],keyOk |-> TRUE,active |-> [g1 |-> TRUE, g2 |-> FALSE],used |-> {},issued |-> {"t2"},issuerRing |-> TRUE,reused |-> [g1 |-> FALSE, g2 |-> FALSE]]),
    ([consumed |-> [g1 |-> {}, g2 |-> {}],gen |-> [g1 |-> 0, g2 |-> 0],cache |-> [i1 |-> {"t2"}, i2 |-> {}],log |-> <<[t |-> "t2", i |-> "i1", mode |-> "full", n |-> "n1", grantActive |-> FALSE, keyGood |-> TRUE, stale |-> FALSE]>>,ring |-> [i1 |-> TRUE, i2 |-> TRUE],pending |-> [i1 |-> <<>>, i2 |-> <<>>],keyOk |-> TRUE,active |-> [g1 |-> TRUE, g2 |-> FALSE],used |-> {"n1"},issued |-> {"t2"},issuerRing |-> TRUE,reused |-> [g1 |-> FALSE, g2 |-> FALSE]])
    >>
----


=============================================================================

---- CONFIG MCQAuthKeyProp_TTrace_1797237588 ----
CONSTANTS
    Instances <- MCInstances
    Nonces <- MCNonces
    Tokens <- MCTokens
    Forged <- MCForged
    Grants <- MCGrants
    TokGrant <- MCTokGrant
    MaxGen = 2
    Atomic = FALSE
    CheckKeyOnHit = TRUE
    KeyCheckDb = TRUE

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
\* Generated on Mon Dec 14 14:09:52 IST 2026