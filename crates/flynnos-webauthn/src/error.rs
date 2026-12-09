//! One error type. `code()` is a stable snake_case word: fixtures name the
//! expected refusal by it, and callers log it (never the input).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The challenge id is unknown, already used, or was never issued.
    ChallengeUnknown,
    ChallengeExpired,
    /// Issued for another purpose (sign-in vs registration vs re-check).
    ChallengeWrongPurpose,
    /// Issued for another enrol link or session.
    ChallengeWrongBinding,
    /// The challenge in clientDataJSON is not the one we issued.
    ChallengeMismatch,
    BadClientData,
    WrongType,
    WrongOrigin,
    CrossOrigin,
    BadAuthData,
    BadCbor,
    RpIdHash,
    UserNotPresent,
    UserNotVerified,
    /// Backed-up flag set without the backup-eligible flag.
    BadBackupFlags,
    UnsupportedAlgorithm,
    UnsupportedAttestation,
    BadKey,
    BadSignature,
    /// The signature counter did not go up (a cloned authenticator, or replay).
    CounterRegressed,
    /// The assertion names a different credential than the stored one.
    WrongCredential,
    BadConfig,
}

impl Error {
    pub fn code(self) -> &'static str {
        match self {
            Error::ChallengeUnknown => "challenge_unknown",
            Error::ChallengeExpired => "challenge_expired",
            Error::ChallengeWrongPurpose => "challenge_wrong_purpose",
            Error::ChallengeWrongBinding => "challenge_wrong_binding",
            Error::ChallengeMismatch => "challenge_mismatch",
            Error::BadClientData => "bad_client_data",
            Error::WrongType => "wrong_type",
            Error::WrongOrigin => "wrong_origin",
            Error::CrossOrigin => "cross_origin",
            Error::BadAuthData => "bad_auth_data",
            Error::BadCbor => "bad_cbor",
            Error::RpIdHash => "rp_id_hash",
            Error::UserNotPresent => "user_not_present",
            Error::UserNotVerified => "user_not_verified",
            Error::BadBackupFlags => "bad_backup_flags",
            Error::UnsupportedAlgorithm => "unsupported_algorithm",
            Error::UnsupportedAttestation => "unsupported_attestation",
            Error::BadKey => "bad_key",
            Error::BadSignature => "bad_signature",
            Error::CounterRegressed => "counter_regressed",
            Error::WrongCredential => "wrong_credential",
            Error::BadConfig => "bad_config",
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for Error {}

impl From<crate::cbor::CborError> for Error {
    fn from(_: crate::cbor::CborError) -> Error {
        Error::BadCbor
    }
}
