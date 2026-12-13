//! Policy engine for fine-grained authorization
//!
//! Implements the QAuth Policy Language (QPL) as specified in QAUTH-POLICY.md

use crate::error::{QAuthError, Result};
use chrono::{DateTime, Datelike, NaiveTime, Utc, Weekday};
use glob_match::glob_match;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::IpAddr;
use std::str::FromStr;

/// Policy effect
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effect {
    /// Grant access when the rule matches (overridden by any matching deny).
    Allow,
    /// Refuse access when the rule matches; takes precedence over allow.
    Deny,
}

/// Policy document
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    /// Unique policy identifier (URN)
    pub id: String,
    /// Policy version
    pub version: String,
    /// Human-readable name
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Policy description
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Issuing authority URL
    pub issuer: String,
    /// Policy activation time
    #[serde(skip_serializing_if = "Option::is_none")]
    pub valid_from: Option<DateTime<Utc>>,
    /// Policy expiration time
    #[serde(skip_serializing_if = "Option::is_none")]
    pub valid_until: Option<DateTime<Utc>>,
    /// Parent policy to extend
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extends: Option<String>,
    /// Authorization rules
    pub rules: Vec<Rule>,
    /// Default behavior settings
    #[serde(default)]
    pub defaults: PolicyDefaults,
    /// Custom metadata
    #[serde(default)]
    pub metadata: HashMap<String, serde_json::Value>,
}

/// Default policy behavior
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyDefaults {
    /// Default effect when no rules match
    #[serde(default = "default_deny")]
    pub effect: Effect,
    /// Whether to audit unmatched requests
    #[serde(default)]
    pub audit_unmatched: bool,
    /// Require explicit allow
    #[serde(default = "default_true")]
    pub require_explicit_allow: bool,
}

fn default_deny() -> Effect {
    Effect::Deny
}

fn default_true() -> bool {
    true
}

impl Default for PolicyDefaults {
    fn default() -> Self {
        Self {
            effect: Effect::Deny,
            audit_unmatched: false,
            require_explicit_allow: true,
        }
    }
}

/// Authorization rule
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// Rule identifier
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Rule effect
    pub effect: Effect,
    /// Resource patterns
    pub resources: Vec<String>,
    /// Permitted actions
    pub actions: Vec<String>,
    /// Contextual conditions
    #[serde(default)]
    pub conditions: Conditions,
    /// Rule priority (higher = evaluated first)
    #[serde(default)]
    pub priority: i32,
    /// Audit configuration
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audit: Option<AuditConfig>,
}

/// Rule conditions
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Conditions {
    /// Time-based conditions
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<TimeCondition>,
    /// IP-based conditions
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ip: Option<IpCondition>,
    /// Device conditions
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<DeviceCondition>,
    /// MFA conditions
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mfa: Option<MfaCondition>,
    /// Relationship conditions
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relationship: Option<RelationshipCondition>,
    /// Custom attribute conditions
    #[serde(default)]
    pub custom: HashMap<String, CustomCondition>,
}

/// Time-based condition
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimeCondition {
    /// Start time (HH:MM)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// End time (HH:MM)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    /// Allowed days
    #[serde(skip_serializing_if = "Option::is_none")]
    pub days: Option<Vec<String>>,
    /// Timezone
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    /// Exclude holidays
    #[serde(default)]
    pub not_holidays: bool,
}

/// IP-based condition
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IpCondition {
    /// Allowed IP ranges (CIDR)
    #[serde(default)]
    pub allow_ranges: Vec<String>,
    /// Denied IP ranges (CIDR)
    #[serde(default)]
    pub deny_ranges: Vec<String>,
    /// Require VPN
    #[serde(default)]
    pub require_vpn: bool,
    /// Allowed countries
    #[serde(default)]
    pub geo_allow: Vec<String>,
    /// Denied countries
    #[serde(default)]
    pub geo_deny: Vec<String>,
}

/// Device condition
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceCondition {
    /// Allowed device types
    #[serde(default)]
    pub types: Vec<String>,
    /// Allowed operating systems
    #[serde(default)]
    pub os: Vec<String>,
    /// Require managed device
    #[serde(default)]
    pub managed: bool,
    /// Require device attestation
    #[serde(default)]
    pub attestation_required: bool,
    /// Minimum security level
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_security_level: Option<i32>,
}

/// MFA condition
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MfaCondition {
    /// Require MFA
    #[serde(default)]
    pub required: bool,
    /// Allowed MFA methods
    #[serde(default)]
    pub methods: Vec<String>,
    /// Maximum MFA age in minutes
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_age_minutes: Option<i32>,
    /// Actions requiring step-up MFA
    #[serde(default)]
    pub step_up_for: Vec<String>,
}

/// Relationship condition (ReBAC)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelationshipCondition {
    /// Subject's relationship to resource
    pub subject_is: String,
    /// Whether to check against the resource
    #[serde(default)]
    pub of_resource: bool,
}

/// Custom attribute condition
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum CustomCondition {
    /// Equality check
    Eq {
        /// Expected value.
        eq: serde_json::Value,
    },
    /// Non-equality check
    Ne {
        /// Value that must not match.
        ne: serde_json::Value,
    },
    /// Greater than
    Gt {
        /// Exclusive lower bound.
        gt: serde_json::Value,
    },
    /// Greater than or equal
    Gte {
        /// Inclusive lower bound.
        gte: serde_json::Value,
    },
    /// Less than
    Lt {
        /// Exclusive upper bound.
        lt: serde_json::Value,
    },
    /// Less than or equal
    Lte {
        /// Inclusive upper bound.
        lte: serde_json::Value,
    },
    /// In array
    In {
        /// Allowed values.
        r#in: Vec<serde_json::Value>,
    },
    /// Not in array
    NotIn {
        /// Forbidden values.
        not_in: Vec<serde_json::Value>,
    },
    /// String contains
    Contains {
        /// Required substring.
        contains: String,
    },
    /// Regex match
    Matches {
        /// Regular expression the value must match.
        matches: String,
    },
}

/// Audit configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuditConfig {
    /// Audit level
    #[serde(default = "default_audit_level")]
    pub level: String,
    /// Log request details
    #[serde(default)]
    pub log_request: bool,
    /// Log response details
    #[serde(default)]
    pub log_response: bool,
    /// Notification emails
    #[serde(default)]
    pub notify: Vec<String>,
    /// Alert on deny
    #[serde(default)]
    pub alert_on_deny: bool,
}

fn default_audit_level() -> String {
    "medium".to_string()
}

/// Context for policy evaluation
#[derive(Debug, Clone, Default)]
pub struct EvaluationContext {
    /// Subject attributes
    pub subject: SubjectContext,
    /// Resource attributes
    pub resource: ResourceContext,
    /// Request attributes
    pub request: RequestContext,
    /// Environment attributes
    pub env: EnvironmentContext,
}

/// Subject context
#[derive(Debug, Clone, Default)]
pub struct SubjectContext {
    /// Subject ID
    pub id: String,
    /// Email
    pub email: Option<String>,
    /// Roles
    pub roles: Vec<String>,
    /// Groups
    pub groups: Vec<String>,
    /// Custom attributes
    pub attributes: HashMap<String, serde_json::Value>,
}

/// Resource context
#[derive(Debug, Clone, Default)]
pub struct ResourceContext {
    /// Resource path
    pub path: String,
    /// Resource owner
    pub owner: Option<String>,
    /// Resource type
    pub resource_type: Option<String>,
    /// Custom attributes
    pub attributes: HashMap<String, serde_json::Value>,
}

/// Request context
#[derive(Debug, Clone)]
pub struct RequestContext {
    /// Action being performed
    pub action: String,
    /// HTTP method
    pub method: Option<String>,
    /// Client IP
    pub ip: Option<String>,
    /// Request timestamp
    pub timestamp: DateTime<Utc>,
    /// Device type
    pub device_type: Option<String>,
    /// Operating system
    pub os: Option<String>,
    /// Is managed device
    pub managed_device: bool,
    /// Has device attestation
    pub device_attested: bool,
    /// Device security level
    pub security_level: Option<i32>,
    /// MFA verified
    pub mfa_verified: bool,
    /// MFA method used
    pub mfa_method: Option<String>,
    /// MFA verification time
    pub mfa_time: Option<DateTime<Utc>>,
    /// Is VPN connection
    pub is_vpn: bool,
    /// Geo country code
    pub geo_country: Option<String>,
}

impl Default for RequestContext {
    fn default() -> Self {
        Self {
            action: String::new(),
            method: None,
            ip: None,
            timestamp: Utc::now(),
            device_type: None,
            os: None,
            managed_device: false,
            device_attested: false,
            security_level: None,
            mfa_verified: false,
            mfa_method: None,
            mfa_time: None,
            is_vpn: false,
            geo_country: None,
        }
    }
}

/// Environment context
#[derive(Debug, Clone, Default)]
pub struct EnvironmentContext {
    /// Deployment region
    pub region: Option<String>,
    /// Custom attributes
    pub attributes: HashMap<String, serde_json::Value>,
}

/// Policy evaluation result
#[derive(Debug, Clone)]
pub struct EvaluationResult {
    /// Final decision
    pub effect: Effect,
    /// Matching rule (if any)
    pub matched_rule: Option<String>,
    /// Reason for decision
    pub reason: String,
    /// Audit requirements
    pub audit: Option<AuditConfig>,
}

impl EvaluationResult {
    fn allow(rule_id: Option<String>) -> Self {
        Self {
            effect: Effect::Allow,
            matched_rule: rule_id,
            reason: "Allowed by policy rule".to_string(),
            audit: None,
        }
    }

    fn deny(reason: &str, rule_id: Option<String>) -> Self {
        Self {
            effect: Effect::Deny,
            matched_rule: rule_id,
            reason: reason.to_string(),
            audit: None,
        }
    }

    fn default_deny() -> Self {
        Self {
            effect: Effect::Deny,
            matched_rule: None,
            reason: "No matching rule, default deny".to_string(),
            audit: None,
        }
    }
}

/// Largest accepted policy document (bytes of JSON).
pub const MAX_POLICY_BYTES: usize = 262_144;

impl Policy {
    /// Parse a policy document and statically refuse every construct the
    /// engine would reject (or could not honour) at evaluation time, so a
    /// published policy can never fail open or fail only on live traffic.
    /// `policy_ref` and `issuer` are the registration the document is
    /// published under; the document must name exactly those.
    pub fn parse_validated(json: &str, policy_ref: &str, issuer: &str) -> Result<Self> {
        let bad = |m: &str| QAuthError::PolicyError(m.to_owned());
        if json.len() > MAX_POLICY_BYTES {
            return Err(bad("policy document too large"));
        }
        let policy: Policy = serde_json::from_str(json).map_err(|e| bad(&e.to_string()))?;
        if policy.id != policy_ref || policy.issuer != issuer {
            return Err(bad("policy id or issuer does not match its registration"));
        }
        if policy.version.is_empty() || policy.version.len() > 64 {
            return Err(bad("policy version label must be 1-64 characters"));
        }
        if policy.extends.is_some()
            || policy.defaults.effect != Effect::Deny
            || !policy.defaults.require_explicit_allow
        {
            return Err(bad("unsupported policy defaults or inheritance"));
        }
        if let (Some(from), Some(until)) = (policy.valid_from, policy.valid_until) {
            if until <= from {
                return Err(bad("empty validity window"));
            }
        }
        if policy.rules.is_empty() {
            return Err(bad("policy has no rules"));
        }
        let probe: IpAddr = IpAddr::from([127, 0, 0, 1]);
        for rule in &policy.rules {
            if rule.resources.is_empty() || rule.actions.is_empty() {
                return Err(bad("rule without resources or actions"));
            }
            let c = &rule.conditions;
            if let Some(t) = &c.time {
                if t.not_holidays || t.timezone.as_deref().is_some_and(|tz| tz != "UTC") {
                    return Err(bad("unsupported holiday or timezone condition"));
                }
                for hm in [&t.after, &t.before].into_iter().flatten() {
                    NaiveTime::parse_from_str(hm, "%H:%M").map_err(|_| bad("invalid time"))?;
                }
                const DAYS: [&str; 7] = [
                    "monday",
                    "tuesday",
                    "wednesday",
                    "thursday",
                    "friday",
                    "saturday",
                    "sunday",
                ];
                if let Some(days) = &t.days {
                    if days.is_empty()
                        || days
                            .iter()
                            .any(|d| !DAYS.contains(&d.to_lowercase().as_str()))
                    {
                        return Err(bad("invalid day name"));
                    }
                }
            }
            if let Some(ip) = &c.ip {
                for range in ip.allow_ranges.iter().chain(&ip.deny_ranges) {
                    PolicyEngine::ip_in_range(&probe, range)?;
                }
            }
            if let Some(r) = &c.relationship {
                if !r.of_resource || r.subject_is != "owner" {
                    return Err(bad("unsupported relationship"));
                }
            }
            if let Some(m) = &c.mfa {
                if m.max_age_minutes.is_some_and(|v| v <= 0) {
                    return Err(bad("invalid MFA age"));
                }
            }
            for cond in c.custom.values() {
                if let CustomCondition::Matches { matches } = cond {
                    regex::Regex::new(matches).map_err(|_| bad("invalid regular expression"))?;
                }
            }
        }
        Ok(policy)
    }
}

/// Policy engine
pub struct PolicyEngine {
    /// Loaded policies
    policies: HashMap<String, Policy>,
}

impl PolicyEngine {
    /// Create a new policy engine
    pub fn new() -> Self {
        Self {
            policies: HashMap::new(),
        }
    }

    /// Load a policy
    pub fn load_policy(&mut self, policy: Policy) {
        self.policies.insert(policy.id.clone(), policy);
    }

    /// Load a policy from JSON
    pub fn load_policy_json(&mut self, json: &str) -> Result<()> {
        let policy: Policy =
            serde_json::from_str(json).map_err(|e| QAuthError::PolicyError(e.to_string()))?;
        self.load_policy(policy);
        Ok(())
    }

    /// Get a policy by ID
    pub fn get_policy(&self, id: &str) -> Option<&Policy> {
        self.policies.get(id)
    }

    /// Evaluate a policy
    pub fn evaluate(
        &self,
        policy_id: &str,
        context: &EvaluationContext,
    ) -> Result<EvaluationResult> {
        let policy = self
            .policies
            .get(policy_id)
            .ok_or_else(|| QAuthError::PolicyError(format!("Policy not found: {}", policy_id)))?;

        // Check policy validity period
        if let Some(valid_from) = policy.valid_from {
            if context.request.timestamp < valid_from {
                return Ok(EvaluationResult::deny("Policy not yet valid", None));
            }
        }
        if let Some(valid_until) = policy.valid_until {
            if context.request.timestamp > valid_until {
                return Ok(EvaluationResult::deny("Policy expired", None));
            }
        }

        if policy.extends.is_some()
            || policy.defaults.effect != Effect::Deny
            || !policy.defaults.require_explicit_allow
        {
            return Err(QAuthError::PolicyError(
                "Unsupported policy defaults or inheritance".into(),
            ));
        }

        // Sort rules by priority (descending)
        let mut rules: Vec<&Rule> = policy.rules.iter().collect();
        rules.sort_by(|a, b| b.priority.cmp(&a.priority));

        // A matching explicit denial takes precedence over every allow.
        // Evaluate all applicable rules; missing or unsupported condition evidence fails closed.
        let mut allowed = None;
        for rule in rules {
            if self.matches_rule(rule, context)? {
                let mut result = match rule.effect {
                    Effect::Allow => EvaluationResult::allow(rule.id.clone()),
                    Effect::Deny => {
                        EvaluationResult::deny("Denied by policy rule", rule.id.clone())
                    },
                };
                result.audit = rule.audit.clone();
                if rule.effect == Effect::Deny {
                    return Ok(result);
                }
                if allowed.is_none() {
                    allowed = Some(result);
                }
            }
        }
        Ok(allowed.unwrap_or_else(EvaluationResult::default_deny))
    }

    /// Check if a rule matches the context
    fn matches_rule(&self, rule: &Rule, context: &EvaluationContext) -> Result<bool> {
        // Check resource matches
        if !self.matches_resources(&rule.resources, &context.resource.path) {
            return Ok(false);
        }

        // Check action matches
        if !self.matches_actions(&rule.actions, &context.request.action) {
            return Ok(false);
        }

        // Check conditions
        if !self.matches_conditions(&rule.conditions, context)? {
            return Ok(false);
        }

        Ok(true)
    }

    /// Check if resource matches any pattern
    fn matches_resources(&self, patterns: &[String], resource: &str) -> bool {
        for pattern in patterns {
            if pattern == "*" || pattern == "**" {
                return true;
            }
            if glob_match(pattern, resource) {
                return true;
            }
        }
        false
    }

    /// Check if action matches
    fn matches_actions(&self, allowed: &[String], action: &str) -> bool {
        for a in allowed {
            if a == "*" || a == action {
                return true;
            }
        }
        false
    }

    /// Check all conditions
    fn matches_conditions(
        &self,
        conditions: &Conditions,
        context: &EvaluationContext,
    ) -> Result<bool> {
        // Time condition
        if let Some(ref time_cond) = conditions.time {
            if !self.matches_time_condition(time_cond, &context.request.timestamp)? {
                return Ok(false);
            }
        }

        // IP condition
        if let Some(ref ip_cond) = conditions.ip {
            if !self.matches_ip_condition(ip_cond, context)? {
                return Ok(false);
            }
        }

        // Device condition
        if let Some(ref device_cond) = conditions.device {
            if !self.matches_device_condition(device_cond, context) {
                return Ok(false);
            }
        }

        // MFA condition
        if let Some(ref mfa_cond) = conditions.mfa {
            if !self.matches_mfa_condition(mfa_cond, context) {
                return Ok(false);
            }
        }

        // Only explicit owner relationship is implemented; all other relationship
        // semantics require a trusted relationship provider and are rejected.
        if let Some(ref relationship) = conditions.relationship {
            if !relationship.of_resource || relationship.subject_is != "owner" {
                return Err(QAuthError::PolicyError("Unsupported relationship".into()));
            }
            let owner =
                context.resource.owner.as_ref().ok_or_else(|| {
                    QAuthError::PolicyError("Missing trusted resource owner".into())
                })?;
            if owner != &context.subject.id {
                return Ok(false);
            }
        }
        // Custom conditions
        for (key, cond) in &conditions.custom {
            if !self.matches_custom_condition(key, cond, context)? {
                return Ok(false);
            }
        }

        Ok(true)
    }

    /// Check time condition
    fn matches_time_condition(
        &self,
        cond: &TimeCondition,
        timestamp: &DateTime<Utc>,
    ) -> Result<bool> {
        if cond.not_holidays || cond.timezone.as_deref().is_some_and(|tz| tz != "UTC") {
            return Err(QAuthError::PolicyError(
                "Unsupported holiday or timezone condition".into(),
            ));
        }
        let time = timestamp.time();

        // Check after time
        if let Some(ref after) = cond.after {
            let after_time = NaiveTime::parse_from_str(after, "%H:%M")
                .map_err(|_| QAuthError::PolicyError("Invalid time format".into()))?;
            if time < after_time {
                return Ok(false);
            }
        }

        // Check before time
        if let Some(ref before) = cond.before {
            let before_time = NaiveTime::parse_from_str(before, "%H:%M")
                .map_err(|_| QAuthError::PolicyError("Invalid time format".into()))?;
            if time > before_time {
                return Ok(false);
            }
        }

        // Check days
        if let Some(ref days) = cond.days {
            let day = timestamp.weekday();
            let day_str = match day {
                Weekday::Mon => "monday",
                Weekday::Tue => "tuesday",
                Weekday::Wed => "wednesday",
                Weekday::Thu => "thursday",
                Weekday::Fri => "friday",
                Weekday::Sat => "saturday",
                Weekday::Sun => "sunday",
            };
            if !days.iter().any(|d| d.to_lowercase() == day_str) {
                return Ok(false);
            }
        }

        Ok(true)
    }

    /// Check IP conditions with exact IPv4/IPv6 prefix matching.
    fn matches_ip_condition(
        &self,
        cond: &IpCondition,
        context: &EvaluationContext,
    ) -> Result<bool> {
        if cond.require_vpn && !context.request.is_vpn {
            return Ok(false);
        }
        if !cond.geo_allow.is_empty() || !cond.geo_deny.is_empty() {
            let country = context
                .request
                .geo_country
                .as_ref()
                .ok_or_else(|| QAuthError::PolicyError("Missing trusted geography".into()))?;
            if cond.geo_deny.contains(country)
                || (!cond.geo_allow.is_empty() && !cond.geo_allow.contains(country))
            {
                return Ok(false);
            }
        }
        if !cond.allow_ranges.is_empty() || !cond.deny_ranges.is_empty() {
            let ip = context
                .request
                .ip
                .as_deref()
                .and_then(|v| IpAddr::from_str(v).ok())
                .ok_or_else(|| QAuthError::PolicyError("Missing trusted IP".into()))?;
            let mut denied = false;
            let mut allowed = cond.allow_ranges.is_empty();
            for range in &cond.deny_ranges {
                denied |= Self::ip_in_range(&ip, range)?;
            }
            for range in &cond.allow_ranges {
                allowed |= Self::ip_in_range(&ip, range)?;
            }
            if denied || !allowed {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn ip_in_range(ip: &IpAddr, range: &str) -> Result<bool> {
        let bad = || QAuthError::PolicyError("Invalid CIDR condition".into());
        let (network, prefix) = match range.split_once('/') {
            Some((network, prefix)) => (
                IpAddr::from_str(network).map_err(|_| bad())?,
                Some(prefix.parse::<u32>().map_err(|_| bad())?),
            ),
            None => (IpAddr::from_str(range).map_err(|_| bad())?, None),
        };
        let width = if network.is_ipv4() { 32 } else { 128 };
        let prefix = prefix.unwrap_or(width);
        if prefix > width {
            return Err(bad());
        }
        match (ip, network) {
            (IpAddr::V4(address), IpAddr::V4(network)) => {
                let mask = if prefix == 0 {
                    0
                } else {
                    u32::MAX << (32 - prefix)
                };
                Ok((u32::from(*address) & mask) == (u32::from(network) & mask))
            },
            (IpAddr::V6(address), IpAddr::V6(network)) => {
                let mask = if prefix == 0 {
                    0
                } else {
                    u128::MAX << (128 - prefix)
                };
                Ok((u128::from(*address) & mask) == (u128::from(network) & mask))
            },
            _ => Ok(false),
        }
    }

    /// Check device condition
    fn matches_device_condition(
        &self,
        cond: &DeviceCondition,
        context: &EvaluationContext,
    ) -> bool {
        // Check device type
        if !cond.types.is_empty() {
            if let Some(ref dt) = context.request.device_type {
                if !cond.types.iter().any(|t| t.eq_ignore_ascii_case(dt)) {
                    return false;
                }
            } else {
                return false;
            }
        }

        // Check OS
        if !cond.os.is_empty() {
            if let Some(ref os) = context.request.os {
                if !cond.os.iter().any(|o| o.eq_ignore_ascii_case(os)) {
                    return false;
                }
            } else {
                return false;
            }
        }

        // Check managed device
        if cond.managed && !context.request.managed_device {
            return false;
        }

        // Check attestation
        if cond.attestation_required && !context.request.device_attested {
            return false;
        }

        // Check security level
        if let Some(min_level) = cond.min_security_level {
            if let Some(level) = context.request.security_level {
                if level < min_level {
                    return false;
                }
            } else {
                return false;
            }
        }

        true
    }

    /// Check MFA condition
    fn matches_mfa_condition(&self, cond: &MfaCondition, context: &EvaluationContext) -> bool {
        // Check if MFA is required
        if cond.required && !context.request.mfa_verified {
            return false;
        }

        // Check MFA method
        if !cond.methods.is_empty() {
            if !context.request.mfa_verified {
                return false;
            }
            if let Some(ref method) = context.request.mfa_method {
                if !cond.methods.iter().any(|m| m.eq_ignore_ascii_case(method)) {
                    return false;
                }
            } else {
                return false;
            }
        }

        // Check MFA age
        if let Some(max_age) = cond.max_age_minutes {
            if !context.request.mfa_verified || max_age < 0 {
                return false;
            }
            let Some(mfa_time) = context.request.mfa_time else {
                return false;
            };
            let age = (context.request.timestamp - mfa_time).num_seconds();
            if age < 0 || age > i64::from(max_age) * 60 {
                return false;
            }
        }

        // Check step-up requirements
        if cond.step_up_for.contains(&context.request.action) && !context.request.mfa_verified {
            return false;
        }

        true
    }

    /// Check custom condition
    fn matches_custom_condition(
        &self,
        key: &str,
        cond: &CustomCondition,
        context: &EvaluationContext,
    ) -> Result<bool> {
        // Look up the value in subject attributes
        let value = context
            .subject
            .attributes
            .get(key)
            .cloned()
            .ok_or_else(|| {
                QAuthError::PolicyError("Missing authenticated policy attribute".into())
            })?;

        match cond {
            CustomCondition::Eq { eq } => Ok(&value == eq),
            CustomCondition::Ne { ne } => Ok(&value != ne),
            CustomCondition::Gt { gt } => Ok(self
                .compare_values(&value, gt)
                .map(|o| o > 0)
                .unwrap_or(false)),
            CustomCondition::Gte { gte } => Ok(self
                .compare_values(&value, gte)
                .map(|o| o >= 0)
                .unwrap_or(false)),
            CustomCondition::Lt { lt } => Ok(self
                .compare_values(&value, lt)
                .map(|o| o < 0)
                .unwrap_or(false)),
            CustomCondition::Lte { lte } => Ok(self
                .compare_values(&value, lte)
                .map(|o| o <= 0)
                .unwrap_or(false)),
            CustomCondition::In { r#in } => Ok(r#in.contains(&value)),
            CustomCondition::NotIn { not_in } => Ok(!not_in.contains(&value)),
            CustomCondition::Contains { contains } => {
                if let serde_json::Value::String(s) = &value {
                    Ok(s.contains(contains))
                } else {
                    Ok(false)
                }
            },
            CustomCondition::Matches { matches } => {
                if let serde_json::Value::String(s) = &value {
                    let re = regex::Regex::new(matches)
                        .map_err(|e| QAuthError::PolicyError(e.to_string()))?;
                    Ok(re.is_match(s))
                } else {
                    Ok(false)
                }
            },
        }
    }

    /// Compare two JSON values
    fn compare_values(&self, a: &serde_json::Value, b: &serde_json::Value) -> Option<i32> {
        match (a, b) {
            (serde_json::Value::Number(a), serde_json::Value::Number(b)) => {
                let a = a.as_f64()?;
                let b = b.as_f64()?;
                Some(if a < b {
                    -1
                } else if a > b {
                    1
                } else {
                    0
                })
            },
            (serde_json::Value::String(a), serde_json::Value::String(b)) => Some(a.cmp(b) as i32),
            _ => None,
        }
    }
}

impl Default for PolicyEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REF: &str = "urn:qauth:t:read";
    const ISS: &str = "https://qauth.example.test/";

    fn doc(rule_extra: &str, top_extra: &str) -> String {
        format!(
            r#"{{"id":"{REF}","version":"v1","issuer":"{ISS}"{top_extra},
               "rules":[{{"effect":"allow","resources":["demo/*"],"actions":["read"]{rule_extra}}}]}}"#
        )
    }

    #[test]
    fn publication_validator_accepts_supported_policies() {
        assert!(Policy::parse_validated(&doc("", ""), REF, ISS).is_ok());
        let fixture = include_str!("../../deploy/fixture-policy.json");
        assert!(Policy::parse_validated(
            fixture,
            "urn:qauth:mac-fixture:resource",
            "https://qauth.example.test/"
        )
        .is_ok());
        let rich = doc(
            r#","conditions":{"time":{"after":"08:00","before":"18:00","days":["Monday"],"timezone":"UTC"},
               "ip":{"allow_ranges":["10.0.0.0/8","2001:db8::/32"]},
               "relationship":{"subject_is":"owner","of_resource":true},
               "custom":{"dept":{"matches":"^eng-[a-z]+$"}}}"#,
            "",
        );
        assert!(Policy::parse_validated(&rich, REF, ISS).is_ok());
    }

    #[test]
    fn publication_validator_refuses_unsupported_or_ambiguous_policies() {
        let refuse = |json: String, why: &str| {
            assert!(Policy::parse_validated(&json, REF, ISS).is_err(), "{why}");
        };
        refuse(doc("", r#","extends":"urn:other""#), "inheritance");
        refuse(
            doc("", r#","defaults":{"effect":"allow"}"#),
            "default allow",
        );
        refuse(
            doc("", r#","defaults":{"require_explicit_allow":false}"#),
            "implicit allow",
        );
        refuse(doc("", r#","unknown":1"#), "unknown field");
        refuse(
            doc(r#","conditions":{"time":{"timezone":"Asia/Kolkata"}}"#, ""),
            "timezone",
        );
        refuse(
            doc(r#","conditions":{"time":{"not_holidays":true}}"#, ""),
            "holidays",
        );
        refuse(
            doc(r#","conditions":{"time":{"after":"25:00"}}"#, ""),
            "bad time",
        );
        refuse(
            doc(r#","conditions":{"time":{"days":["funday"]}}"#, ""),
            "bad day",
        );
        refuse(
            doc(
                r#","conditions":{"ip":{"allow_ranges":["10.0.0.0/33"]}}"#,
                "",
            ),
            "bad CIDR",
        );
        refuse(
            doc(
                r#","conditions":{"relationship":{"subject_is":"manager","of_resource":true}}"#,
                "",
            ),
            "relationship",
        );
        refuse(
            doc(r#","conditions":{"custom":{"x":{"matches":"("}}}"#, ""),
            "bad regex",
        );
        refuse(
            doc(r#","conditions":{"mfa":{"max_age_minutes":0}}"#, ""),
            "mfa age",
        );
        refuse(
            doc(
                "",
                r#","valid_from":"2026-01-02T00:00:00Z","valid_until":"2026-01-01T00:00:00Z""#,
            ),
            "window",
        );
        refuse(doc("", "").replace(REF, "urn:qauth:t:other"), "id mismatch");
        refuse(
            doc("", "").replace(ISS, "https://evil.example/"),
            "issuer mismatch",
        );
        refuse(
            doc("", "").replace(r#""resources":["demo/*"]"#, r#""resources":[]"#),
            "no resources",
        );
        refuse(
            format!(r#"{{"id":"{REF}","version":"v1","issuer":"{ISS}","rules":[]}}"#),
            "no rules",
        );
        refuse(
            doc("", "").replace(r#""version":"v1""#, r#""version":"""#),
            "empty version",
        );
        refuse(" ".repeat(MAX_POLICY_BYTES + 1), "too large");
    }

    fn create_test_policy() -> Policy {
        serde_json::from_str(
            r#"
            {
                "id": "urn:qauth:policy:test",
                "version": "2026-01-30",
                "issuer": "https://auth.example.com",
                "rules": [
                    {
                        "id": "rule-1",
                        "effect": "allow",
                        "resources": ["projects/*"],
                        "actions": ["read", "list"],
                        "priority": 100
                    },
                    {
                        "id": "rule-2",
                        "effect": "allow",
                        "resources": ["projects/123"],
                        "actions": ["read", "write", "delete"],
                        "priority": 200
                    },
                    {
                        "id": "rule-3",
                        "effect": "deny",
                        "resources": ["admin/**"],
                        "actions": ["*"],
                        "priority": 1000
                    }
                ],
                "defaults": {
                    "effect": "deny"
                }
            }
            "#,
        )
        .unwrap()
    }

    #[test]
    fn test_policy_loading() {
        let mut engine = PolicyEngine::new();
        let policy = create_test_policy();
        engine.load_policy(policy);

        assert!(engine.get_policy("urn:qauth:policy:test").is_some());
    }

    #[test]
    fn test_allow_read_projects() {
        let mut engine = PolicyEngine::new();
        engine.load_policy(create_test_policy());

        let context = EvaluationContext {
            resource: ResourceContext {
                path: "projects/456".to_string(),
                ..Default::default()
            },
            request: RequestContext {
                action: "read".to_string(),
                timestamp: Utc::now(),
                ..Default::default()
            },
            ..Default::default()
        };

        let result = engine.evaluate("urn:qauth:policy:test", &context).unwrap();
        assert_eq!(result.effect, Effect::Allow);
    }

    #[test]
    fn test_allow_write_specific_project() {
        let mut engine = PolicyEngine::new();
        engine.load_policy(create_test_policy());

        let context = EvaluationContext {
            resource: ResourceContext {
                path: "projects/123".to_string(),
                ..Default::default()
            },
            request: RequestContext {
                action: "write".to_string(),
                timestamp: Utc::now(),
                ..Default::default()
            },
            ..Default::default()
        };

        let result = engine.evaluate("urn:qauth:policy:test", &context).unwrap();
        assert_eq!(result.effect, Effect::Allow);
        assert_eq!(result.matched_rule, Some("rule-2".to_string()));
    }

    #[test]
    fn test_deny_admin_access() {
        let mut engine = PolicyEngine::new();
        engine.load_policy(create_test_policy());

        let context = EvaluationContext {
            resource: ResourceContext {
                path: "admin/settings".to_string(),
                ..Default::default()
            },
            request: RequestContext {
                action: "read".to_string(),
                timestamp: Utc::now(),
                ..Default::default()
            },
            ..Default::default()
        };

        let result = engine.evaluate("urn:qauth:policy:test", &context).unwrap();
        assert_eq!(result.effect, Effect::Deny);
    }

    #[test]
    fn test_deny_unmatched() {
        let mut engine = PolicyEngine::new();
        engine.load_policy(create_test_policy());

        let context = EvaluationContext {
            resource: ResourceContext {
                path: "unknown/resource".to_string(),
                ..Default::default()
            },
            request: RequestContext {
                action: "read".to_string(),
                timestamp: Utc::now(),
                ..Default::default()
            },
            ..Default::default()
        };

        let result = engine.evaluate("urn:qauth:policy:test", &context).unwrap();
        assert_eq!(result.effect, Effect::Deny);
        assert!(result.matched_rule.is_none());
    }

    #[test]
    fn test_time_condition() {
        let policy: Policy = serde_json::from_str(
            r#"
            {
                "id": "urn:qauth:policy:time-test",
                "version": "2026-01-30",
                "issuer": "https://auth.example.com",
                "rules": [
                    {
                        "effect": "allow",
                        "resources": ["*"],
                        "actions": ["*"],
                        "conditions": {
                            "time": {
                                "after": "09:00",
                                "before": "17:00"
                            }
                        }
                    }
                ]
            }
            "#,
        )
        .unwrap();

        let mut engine = PolicyEngine::new();
        engine.load_policy(policy);

        // Test would depend on current time - in a real scenario, you'd mock the time
    }

    #[test]
    fn test_mfa_condition() {
        let policy: Policy = serde_json::from_str(
            r#"
            {
                "id": "urn:qauth:policy:mfa-test",
                "version": "2026-01-30",
                "issuer": "https://auth.example.com",
                "rules": [
                    {
                        "effect": "allow",
                        "resources": ["sensitive/*"],
                        "actions": ["*"],
                        "conditions": {
                            "mfa": {
                                "required": true,
                                "methods": ["totp", "webauthn"]
                            }
                        }
                    }
                ]
            }
            "#,
        )
        .unwrap();

        let mut engine = PolicyEngine::new();
        engine.load_policy(policy);

        // Without MFA
        let context_no_mfa = EvaluationContext {
            resource: ResourceContext {
                path: "sensitive/data".to_string(),
                ..Default::default()
            },
            request: RequestContext {
                action: "read".to_string(),
                mfa_verified: false,
                timestamp: Utc::now(),
                ..Default::default()
            },
            ..Default::default()
        };

        let result = engine
            .evaluate("urn:qauth:policy:mfa-test", &context_no_mfa)
            .unwrap();
        assert_eq!(result.effect, Effect::Deny);

        // With MFA
        let context_with_mfa = EvaluationContext {
            resource: ResourceContext {
                path: "sensitive/data".to_string(),
                ..Default::default()
            },
            request: RequestContext {
                action: "read".to_string(),
                mfa_verified: true,
                mfa_method: Some("totp".to_string()),
                timestamp: Utc::now(),
                ..Default::default()
            },
            ..Default::default()
        };

        let result = engine
            .evaluate("urn:qauth:policy:mfa-test", &context_with_mfa)
            .unwrap();
        assert_eq!(result.effect, Effect::Allow);
    }

    #[test]
    fn test_custom_condition() {
        let policy: Policy = serde_json::from_str(
            r#"
            {
                "id": "urn:qauth:policy:custom-test",
                "version": "2026-01-30",
                "issuer": "https://auth.example.com",
                "rules": [
                    {
                        "effect": "allow",
                        "resources": ["*"],
                        "actions": ["*"],
                        "conditions": {
                            "custom": {
                                "role": {"in": ["admin", "superuser"]},
                                "level": {"gte": 3}
                            }
                        }
                    }
                ]
            }
            "#,
        )
        .unwrap();

        let mut engine = PolicyEngine::new();
        engine.load_policy(policy);

        // With matching attributes
        let mut attributes = HashMap::new();
        attributes.insert("role".to_string(), serde_json::json!("admin"));
        attributes.insert("level".to_string(), serde_json::json!(5));

        let context = EvaluationContext {
            subject: SubjectContext {
                attributes,
                ..Default::default()
            },
            resource: ResourceContext {
                path: "anything".to_string(),
                ..Default::default()
            },
            request: RequestContext {
                action: "read".to_string(),
                timestamp: Utc::now(),
                ..Default::default()
            },
            ..Default::default()
        };

        let result = engine
            .evaluate("urn:qauth:policy:custom-test", &context)
            .unwrap();
        assert_eq!(result.effect, Effect::Allow);
    }
}

#[cfg(test)]
mod hardened_policy_tests {
    use super::*;
    #[test]
    fn exact_prefixes_and_invalid_prefixes() {
        let ip: IpAddr = "192.168.4.17".parse().unwrap();
        assert!(PolicyEngine::ip_in_range(&ip, "192.168.4.0/24").unwrap());
        assert!(!PolicyEngine::ip_in_range(&ip, "192.168.5.0/24").unwrap());
        assert!(PolicyEngine::ip_in_range(&ip, "0.0.0.0/0").unwrap());
        assert!(PolicyEngine::ip_in_range(&ip, "192.168.4.0/33").is_err());
        let ip: IpAddr = "2001:db8::1".parse().unwrap();
        assert!(PolicyEngine::ip_in_range(&ip, "2001:db8::/32").unwrap());
        assert!(!PolicyEngine::ip_in_range(&ip, "2001:db9::/32").unwrap());
    }
    #[test]
    fn explicit_denial_overrides_priority() {
        let mut e = PolicyEngine::new();
        e.load_policy_json(r#"{"id":"p","version":"v1","issuer":"i","rules":[{"effect":"allow","resources":["*"],"actions":["*"],"priority":99},{"effect":"deny","resources":["*"],"actions":["*"],"priority":0}]}"#).unwrap();
        let mut c = EvaluationContext::default();
        c.resource.path = "resource".into();
        c.request.action = "read".into();
        assert_eq!(e.evaluate("p", &c).unwrap().effect, Effect::Deny);
        assert!(e.load_policy_json(r#"{"id":"p","version":"v1","issuer":"i","rules":[{"effect":"allow","resources":["*"],"actions":["*"],"conditions":{"misspelled_constraint":true}}]}"#).is_err());
    }
}
