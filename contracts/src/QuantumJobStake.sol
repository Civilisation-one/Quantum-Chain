// SPDX-License-Identifier: MIT
pragma solidity ^0.8.20;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {
    AccessControlDefaultAdminRules
} from "@openzeppelin/contracts/access/extensions/AccessControlDefaultAdminRules.sol";
import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";

import {CivilisationOneD10} from "./CivilisationOneD10.sol";

/**
 * @title QuantumJobStake
 * @notice wTSRQ stake that gates the quantum resource tier: an account must keep at least
 *         `minStake` (default 0.0009 wTSRQ) bonded to run quantum jobs.
 *
 * Slashing follows Tessarq's "slow" design:
 * - at most 7% of the stake per offence (MAX_SLASH_BPS),
 * - applied as a drip over 23 epochs of 1 hour (1/23 per completed epoch),
 * - the account is jailed (ineligible) and its stake frozen for the whole drip,
 * - every slash must cite evidence already anchored in C1-DePIN-D10.
 * Slashed wTSRQ goes to `slashSink` (the rewards pool), never to the slasher.
 */
contract QuantumJobStake is AccessControlDefaultAdminRules, ReentrancyGuard {
    using SafeERC20 for IERC20;

    bytes32 public constant SLASHER_ROLE = keccak256("SLASHER_ROLE");

    uint256 public constant EPOCH = 1 hours;
    uint256 public constant DRIP_EPOCHS = 23;
    uint256 public constant MAX_SLASH_BPS = 700; // 7%
    uint256 public constant BPS = 10_000;
    /// @notice Longer than the drip, so stake leaving the tier stays slashable for a full drip.
    uint256 public constant UNBONDING_PERIOD = 24 hours;

    IERC20 public immutable wtsrq;
    CivilisationOneD10 public immutable d10;

    uint256 public minStake;
    address public slashSink;

    struct Position {
        uint256 staked;
        uint256 unbonding;
        uint64 unbondingReadyAt;
    }

    struct Penalty {
        uint256 total; // amount being dripped
        uint256 applied; // amount already taken
        uint64 start; // drip start timestamp
        bytes32 evidence; // D10 commitment
    }

    mapping(address => Position) public positions;
    mapping(address => Penalty) public penalties;
    /// @notice D10 evidence already used for a slash (each offence can be punished once).
    mapping(bytes32 => bool) public evidenceUsed;

    event Staked(address indexed account, uint256 amount);
    event UnstakeRequested(address indexed account, uint256 amount, uint64 readyAt);
    event Withdrawn(address indexed account, uint256 amount);
    event Slashed(address indexed account, bytes32 indexed evidence, uint256 bps, uint256 amount);
    event PenaltyApplied(address indexed account, uint256 amount);
    event MinStakeChanged(uint256 minStake);
    event SlashSinkChanged(address indexed sink);

    error ZeroAmount();
    error InsufficientStake();
    error NotReady();
    error StakeFrozen();
    error SlashTooLarge();
    error UnknownEvidence();
    error ZeroAddress();
    error EvidenceAlreadyUsed();
    error WrongEvidenceType();
    error AlreadyJailed();

    constructor(IERC20 wtsrq_, CivilisationOneD10 d10_, address admin, address slashSink_, uint256 minStake_)
        AccessControlDefaultAdminRules(3 days, admin)
    {
        if (address(wtsrq_) == address(0) || address(d10_) == address(0) || slashSink_ == address(0)) {
            revert ZeroAddress();
        }
        if (minStake_ == 0) revert ZeroAmount();
        wtsrq = wtsrq_;
        d10 = d10_;
        slashSink = slashSink_;
        minStake = minStake_;
    }

    // ----------------------------------------------------------------- views

    function remainingPenalty(address account) public view returns (uint256) {
        Penalty storage p = penalties[account];
        return p.total - p.applied;
    }

    /// @notice Penalty amount that has become due but not yet been taken.
    function duePenalty(address account) public view returns (uint256) {
        Penalty storage p = penalties[account];
        if (p.total == p.applied) return 0;
        uint256 epochs = (block.timestamp - p.start) / EPOCH;
        if (epochs > DRIP_EPOCHS) epochs = DRIP_EPOCHS;
        return (p.total * epochs) / DRIP_EPOCHS - p.applied;
    }

    /// @notice Jailed for the full 23-epoch drip; afterwards the whole penalty is due (settled lazily).
    function isJailed(address account) public view returns (bool) {
        uint64 start = penalties[account].start;
        return start != 0 && block.timestamp < start + DRIP_EPOCHS * EPOCH;
    }

    /// @notice Whether `account` may run quantum jobs right now.
    function isEligible(address account) external view returns (bool) {
        return !isJailed(account)
            && positions[account].staked - _min(positions[account].staked, duePenalty(account)) >= minStake;
    }

    // ----------------------------------------------------------------- staking

    function stake(uint256 amount) external nonReentrant {
        if (amount == 0) revert ZeroAmount();
        _settle(msg.sender);
        positions[msg.sender].staked += amount;
        wtsrq.safeTransferFrom(msg.sender, address(this), amount);
        emit Staked(msg.sender, amount);
    }

    /// @notice Move stake into unbonding. It stays slashable until withdrawn.
    function requestUnstake(uint256 amount) external nonReentrant {
        if (amount == 0) revert ZeroAmount();
        _settle(msg.sender);
        Position storage pos = positions[msg.sender];
        if (amount + remainingPenalty(msg.sender) > pos.staked) revert InsufficientStake();
        pos.staked -= amount;
        pos.unbonding += amount;
        pos.unbondingReadyAt = uint64(block.timestamp + UNBONDING_PERIOD);
        emit UnstakeRequested(msg.sender, amount, pos.unbondingReadyAt);
    }

    function withdraw() external nonReentrant {
        _settle(msg.sender);
        if (remainingPenalty(msg.sender) != 0) revert StakeFrozen();
        Position storage pos = positions[msg.sender];
        uint256 amount = pos.unbonding;
        if (amount == 0) revert ZeroAmount();
        if (block.timestamp < pos.unbondingReadyAt) revert NotReady();
        pos.unbonding = 0;
        wtsrq.safeTransfer(msg.sender, amount);
        emit Withdrawn(msg.sender, amount);
    }

    /// @notice Anyone may trigger application of a due penalty drip.
    function settle(address account) external nonReentrant {
        _settle(account);
    }

    // ----------------------------------------------------------------- slashing

    /// @notice Start a slow slash of `bps` (<= 7%) of the account's bonded + unbonding stake.
    /// @dev At most one drip runs at a time, so an account never loses more than 7% per 23-epoch
    ///      window, and each D10 DISPUTE commitment can back exactly one slash.
    function slash(address account, uint256 bps, bytes32 evidence) external onlyRole(SLASHER_ROLE) nonReentrant {
        if (bps == 0) revert ZeroAmount();
        if (bps > MAX_SLASH_BPS) revert SlashTooLarge();
        if (!d10.exists(evidence)) revert UnknownEvidence();
        if (d10.getCommitment(evidence).messageType != CivilisationOneD10.MessageType.DISPUTE) {
            revert WrongEvidenceType();
        }
        if (evidenceUsed[evidence]) revert EvidenceAlreadyUsed();
        if (isJailed(account)) revert AlreadyJailed();
        _settle(account); // completes any finished drip, so nothing carries over
        Position storage pos = positions[account];
        uint256 amount = ((pos.staked + pos.unbonding) * bps) / BPS;
        if (amount == 0) revert InsufficientStake();
        evidenceUsed[evidence] = true;
        penalties[account] = Penalty({total: amount, applied: 0, start: uint64(block.timestamp), evidence: evidence});
        emit Slashed(account, evidence, bps, amount);
    }

    // ----------------------------------------------------------------- admin

    function setMinStake(uint256 minStake_) external onlyRole(DEFAULT_ADMIN_ROLE) {
        if (minStake_ == 0) revert ZeroAmount();
        minStake = minStake_;
        emit MinStakeChanged(minStake_);
    }

    function setSlashSink(address sink) external onlyRole(DEFAULT_ADMIN_ROLE) {
        if (sink == address(0)) revert ZeroAddress();
        slashSink = sink;
        emit SlashSinkChanged(sink);
    }

    // ----------------------------------------------------------------- internals

    function _settle(address account) internal {
        uint256 due = duePenalty(account);
        if (due == 0) return;
        Penalty storage p = penalties[account];
        Position storage pos = positions[account];
        p.applied += due;
        uint256 fromStaked = _min(due, pos.staked);
        pos.staked -= fromStaked;
        pos.unbonding -= due - fromStaked; // penalties never exceed staked + unbonding
        wtsrq.safeTransfer(slashSink, due);
        emit PenaltyApplied(account, due);
    }

    function _min(uint256 a, uint256 b) private pure returns (uint256) {
        return a < b ? a : b;
    }
}
