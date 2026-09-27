// SPDX-License-Identifier: MIT
pragma solidity ^0.8.28;

/// @title Civilisation.One Identity Registry — Contract 1 example
/// @notice Stores opaque identity commitments; private identity material stays off-chain.
/// @dev A wallet can register only itself. This does not prove one human per wallet.
contract IdentityRegistry {
    struct Identity {
        bytes32 commitment;
        uint64 version;
        bool active;
    }

    mapping(address => Identity) public identities;
    mapping(bytes32 => bool) public usedCommitments;

    event IdentityRegistered(address indexed wallet, bytes32 indexed commitment, uint64 version);
    event IdentityUpdated(address indexed wallet, bytes32 indexed commitment, uint64 version);
    event IdentityRevoked(address indexed wallet, bytes32 indexed commitment, uint64 version);

    error EmptyCommitment();
    error CommitmentAlreadyUsed();
    error AlreadyActive();
    error NotActive();
    error VersionOverflow();

    /// @notice Register an opaque commitment to a locally generated identity record.
    /// @dev Do not submit a raw DID, name, email, or unsalted hash of predictable data.
    function register(bytes32 commitment) external {
        if (commitment == bytes32(0)) revert EmptyCommitment();
        if (identities[msg.sender].active) revert AlreadyActive();
        if (usedCommitments[commitment]) revert CommitmentAlreadyUsed();

        Identity storage identity = identities[msg.sender];
        if (identity.version == type(uint64).max) revert VersionOverflow();
        usedCommitments[commitment] = true;
        identity.commitment = commitment;
        identity.version += 1;
        identity.active = true;
        emit IdentityRegistered(msg.sender, commitment, identity.version);
    }

    /// @notice Replace a commitment after local key or identity metadata changes.
    function update(bytes32 commitment) external {
        Identity storage identity = identities[msg.sender];
        if (!identity.active) revert NotActive();
        if (commitment == bytes32(0)) revert EmptyCommitment();
        if (usedCommitments[commitment]) revert CommitmentAlreadyUsed();
        if (identity.version == type(uint64).max) revert VersionOverflow();

        usedCommitments[commitment] = true;
        identity.commitment = commitment;
        identity.version += 1;
        emit IdentityUpdated(msg.sender, commitment, identity.version);
    }

    /// @notice Disable this wallet's current identity anchor.
    /// @dev Old commitments and events remain permanently public on the chain.
    function revoke() external {
        Identity storage identity = identities[msg.sender];
        if (!identity.active) revert NotActive();
        identity.active = false;
        emit IdentityRevoked(msg.sender, identity.commitment, identity.version);
    }

    function isActive(address wallet, bytes32 commitment) external view returns (bool) {
        Identity storage identity = identities[wallet];
        return identity.active && identity.commitment == commitment;
    }
}
