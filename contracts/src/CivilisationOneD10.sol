// SPDX-License-Identifier: MIT
pragma solidity ^0.8.20;

import {Ownable, Ownable2Step} from "@openzeppelin/contracts/access/Ownable2Step.sol";

/**
 * @title CivilisationOneD10
 * @notice C1-DePIN-D10 — DePIN Message Commitment Registry.
 *
 * Stores cryptographic commitments to verified off-chain DePIN records (observations, compute
 * receipts, storage proofs, uptime proofs, validator messages, audit events). Raw sensor data,
 * private evidence, personal information, model memory, secrets and large proof objects MUST
 * NOT be stored in this contract.
 *
 * D10 proves that a record existed (integrity, timestamped existence, provenance linkage,
 * tamper evidence). It does NOT prove that the record was true: truth/quality verification is
 * done by the QMC validator/attestation layer before anchoring.
 *
 * Canonical commitment:
 *   C_i = keccak256(chainid, this, nodeId, messageType, payloadHash, C_{i-1}, timestamp, nonce)
 * Each node's commitments form a linear hash chain C_0 -> C_1 -> ... -> C_n: a registration
 * must reference that node's latest commitment (bytes32(0) for its first), and timestamps are
 * non-decreasing along the chain.
 */
contract CivilisationOneD10 is Ownable2Step {
    enum MessageType {
        UNKNOWN,
        NODE_REGISTRATION,
        OBSERVATION,
        COMPUTE_PROOF,
        STORAGE_PROOF,
        UPTIME_PROOF,
        NETWORK_PROOF,
        VALIDATION,
        AUDIT,
        REWARD_RECEIPT,
        DISPUTE
    }

    struct Commitment {
        bytes32 commitmentHash;
        bytes32 payloadHash;
        bytes32 nodeId;
        bytes32 previousCommitment;
        MessageType messageType;
        uint64 timestamp;
        address submitter;
        bool exists;
    }

    /// @notice Maximum amount a commitment timestamp may lead the block timestamp.
    uint256 public constant MAX_FUTURE_DRIFT = 5 minutes;

    mapping(bytes32 => Commitment) private commitments;

    /// @notice Head of each node's commitment chain (bytes32(0) before its first commitment).
    mapping(bytes32 => bytes32) public latestCommitment;

    mapping(address => bool) public authorizedSubmitter;

    uint256 public commitmentCount;

    event CommitmentRegistered(
        bytes32 indexed commitmentId,
        bytes32 indexed nodeId,
        MessageType indexed messageType,
        bytes32 payloadHash,
        bytes32 previousCommitment,
        uint64 timestamp,
        address submitter
    );

    event SubmitterAuthorizationChanged(address indexed account, bool authorized);

    error Unauthorized();
    error ZeroHash();
    error CommitmentAlreadyExists();
    error CommitmentNotFound();
    error InvalidTimestamp();
    error BrokenChain(bytes32 expectedPrevious);

    error RenounceDisabled();

    constructor(address initialAdministrator) Ownable(initialAdministrator) {
        authorizedSubmitter[initialAdministrator] = true;
        emit SubmitterAuthorizationChanged(initialAdministrator, true);
    }

    /// @notice Renouncing would permanently freeze submitter management; rotate instead.
    function renounceOwnership() public view override onlyOwner {
        revert RenounceDisabled();
    }

    modifier onlyAuthorized() {
        if (!authorizedSubmitter[msg.sender]) revert Unauthorized();
        _;
    }

    /// @notice The administrator (owner, transferable in two steps) manages submitters.
    function administrator() external view returns (address) {
        return owner();
    }

    function setAuthorizedSubmitter(address account, bool authorized) external onlyOwner {
        authorizedSubmitter[account] = authorized;
        emit SubmitterAuthorizationChanged(account, authorized);
    }

    /// @notice Deterministically derives the canonical commitment.
    function deriveCommitment(
        bytes32 nodeId,
        MessageType messageType,
        bytes32 payloadHash,
        bytes32 previousCommitment,
        uint64 timestamp,
        uint256 nonce
    ) public view returns (bytes32) {
        return keccak256(
            abi.encode(
                block.chainid, address(this), nodeId, messageType, payloadHash, previousCommitment, timestamp, nonce
            )
        );
    }

    /// @notice Register a commitment to an off-chain DePIN record, extending the node's chain.
    function registerCommitment(
        bytes32 nodeId,
        MessageType messageType,
        bytes32 payloadHash,
        bytes32 previousCommitment,
        uint64 timestamp,
        uint256 nonce
    ) external onlyAuthorized returns (bytes32 commitmentId) {
        if (nodeId == bytes32(0) || payloadHash == bytes32(0)) revert ZeroHash();
        if (timestamp == 0 || timestamp > block.timestamp + MAX_FUTURE_DRIFT) revert InvalidTimestamp();

        bytes32 head = latestCommitment[nodeId];
        if (previousCommitment != head) revert BrokenChain(head);
        if (head != bytes32(0) && timestamp < commitments[head].timestamp) revert InvalidTimestamp();

        commitmentId = deriveCommitment(nodeId, messageType, payloadHash, previousCommitment, timestamp, nonce);
        if (commitments[commitmentId].exists) revert CommitmentAlreadyExists();

        commitments[commitmentId] = Commitment({
            commitmentHash: commitmentId,
            payloadHash: payloadHash,
            nodeId: nodeId,
            previousCommitment: previousCommitment,
            messageType: messageType,
            timestamp: timestamp,
            submitter: msg.sender,
            exists: true
        });
        latestCommitment[nodeId] = commitmentId;
        unchecked {
            commitmentCount++;
        }

        emit CommitmentRegistered(
            commitmentId, nodeId, messageType, payloadHash, previousCommitment, timestamp, msg.sender
        );
    }

    function getCommitment(bytes32 commitmentId) external view returns (Commitment memory c) {
        c = commitments[commitmentId];
        if (!c.exists) revert CommitmentNotFound();
    }

    function exists(bytes32 commitmentId) external view returns (bool) {
        return commitments[commitmentId].exists;
    }

    /// @notice Verify that supplied evidence hashes to the registered payload. Evidence stays off-chain.
    function verifyPayload(bytes32 commitmentId, bytes calldata evidence) external view returns (bool) {
        Commitment storage c = commitments[commitmentId];
        if (!c.exists) revert CommitmentNotFound();
        return keccak256(evidence) == c.payloadHash;
    }
}
