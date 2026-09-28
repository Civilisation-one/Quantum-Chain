// SPDX-License-Identifier: MIT
pragma solidity ^0.8.20;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";

/**
 * @title TessarqVault
 * @notice Holds real USDC (Circle's native USDC on Base) that backs bridged USDC on Tessarq.
 *         docs/design/native-exchange.md §2.
 *
 * Deposits: a user locks USDC here naming a Tessarq address; the `Deposit` event carries a
 * sequential id. The Tessarq bridge committee confirms it on Tessarq, where it's minted once a
 * threshold of members agree.
 *
 * Withdrawals: burning on Tessarq records a withdrawal with a sequential id. Each committee signer
 * approves `(id, recipient, amount)` here with its own transaction; the USDC is released once
 * `threshold` signers have approved exactly the same details, and an id is released at most once.
 * Approvals of different details for the same id never combine.
 *
 * There is no owner, admin key or upgrade path. Changing the signers, threshold or limits takes
 * `threshold` signer approvals of the exact change. Any single signer can pause; resuming takes
 * `threshold`. While paused, deposits and releases stop.
 *
 * Limits bound what a compromised committee or a bug can cost: `vaultCap` on the USDC held, and
 * `dailyLimit` on USDC released per UTC day.
 */
contract TessarqVault is ReentrancyGuard {
    using SafeERC20 for IERC20;

    uint256 public constant MAX_SIGNERS = 16;

    IERC20 public immutable usdc;

    address[] private signers;
    mapping(address => bool) public isSigner;
    uint256 public threshold;
    /// @notice Bumped on every signer-set change, so approvals made under an old set don't count.
    uint64 public signerEpoch;

    uint256 public vaultCap;
    uint256 public dailyLimit;
    uint256 public windowStart;
    uint256 public releasedInWindow;
    bool public paused;

    uint64 public nextDepositId;
    /// @notice Withdrawal ids (from Tessarq) already released.
    mapping(uint64 => bool) public released;

    /// @dev approvals[actionHash][signer]; the hash includes the signer epoch.
    mapping(bytes32 => mapping(address => bool)) private approved;
    mapping(bytes32 => uint256) public approvals;
    /// @notice Actions (by hash) already executed, so none runs twice.
    mapping(bytes32 => bool) public executed;

    event Deposit(uint64 indexed id, address indexed from, bytes32 indexed tessarqRecipient, uint256 amount);
    event WithdrawalApproved(
        uint64 indexed id, address indexed signer, address recipient, uint256 amount, uint256 approvals
    );
    event WithdrawalReleased(uint64 indexed id, address indexed recipient, uint256 amount);
    event ActionApproved(bytes32 indexed action, address indexed signer, uint256 approvals);
    event SignersChanged(address[] signers, uint256 threshold, uint64 epoch);
    event LimitsChanged(uint256 vaultCap, uint256 dailyLimit);
    event Paused(address indexed by);
    event Unpaused();

    error NotSigner();
    error BadSignerSet();
    error ZeroAmount();
    error ZeroRecipient();
    error AmountTooLarge();
    error VaultCapExceeded();
    error DailyLimitExceeded();
    error AlreadyReleased(uint64 id);
    error AlreadyApproved();
    error AlreadyExecuted();
    error IsPaused();
    error NotPaused();
    error FeeOnTransferToken();

    modifier onlySigner() {
        if (!isSigner[msg.sender]) revert NotSigner();
        _;
    }

    modifier whenNotPaused() {
        if (paused) revert IsPaused();
        _;
    }

    constructor(IERC20 usdc_, address[] memory signers_, uint256 threshold_, uint256 vaultCap_, uint256 dailyLimit_) {
        usdc = usdc_;
        _setSigners(signers_, threshold_);
        vaultCap = vaultCap_;
        dailyLimit = dailyLimit_;
        emit LimitsChanged(vaultCap_, dailyLimit_);
    }

    // ------------------------------------------------------------------ deposits

    /// @notice Lock `amount` USDC for `tessarqRecipient` (a 32-byte Tessarq address). Approve the
    ///         vault on the USDC contract first.
    function deposit(uint256 amount, bytes32 tessarqRecipient) external nonReentrant whenNotPaused returns (uint64 id) {
        if (amount == 0) revert ZeroAmount();
        if (tessarqRecipient == bytes32(0)) revert ZeroRecipient();
        // Tessarq amounts are u64.
        if (amount > type(uint64).max) revert AmountTooLarge();
        uint256 before = usdc.balanceOf(address(this));
        if (before + amount > vaultCap) revert VaultCapExceeded();
        usdc.safeTransferFrom(msg.sender, address(this), amount);
        if (usdc.balanceOf(address(this)) != before + amount) revert FeeOnTransferToken();
        id = nextDepositId++;
        emit Deposit(id, msg.sender, tessarqRecipient, amount);
    }

    // ------------------------------------------------------------------ withdrawals

    /// @notice Approve releasing Tessarq withdrawal `id`: `amount` USDC to `recipient`, exactly as
    ///         recorded on Tessarq (`GET /withdrawals/{asset}`). Released at `threshold` approvals.
    function approveWithdrawal(uint64 id, address recipient, uint256 amount)
        external
        onlySigner
        nonReentrant
        whenNotPaused
    {
        if (released[id]) revert AlreadyReleased(id);
        if (recipient == address(0)) revert ZeroRecipient();
        if (amount == 0) revert ZeroAmount();
        bytes32 h = keccak256(abi.encode("withdraw", signerEpoch, id, recipient, amount));
        uint256 n = _approve(h);
        emit WithdrawalApproved(id, msg.sender, recipient, amount, n);
        if (n < threshold) return;

        uint256 today = block.timestamp - (block.timestamp % 1 days);
        if (today != windowStart) {
            windowStart = today;
            releasedInWindow = 0;
        }
        if (releasedInWindow + amount > dailyLimit) revert DailyLimitExceeded();
        releasedInWindow += amount;
        released[id] = true;
        executed[h] = true;
        usdc.safeTransfer(recipient, amount);
        emit WithdrawalReleased(id, recipient, amount);
    }

    // ------------------------------------------------------------------ governance (threshold)

    /// @notice Approve replacing the signer set. Takes effect at `threshold` approvals of the
    ///         current set; approvals of anything under the old set then stop counting.
    function approveSigners(address[] calldata newSigners, uint256 newThreshold, uint256 nonce) external onlySigner {
        bytes32 h = keccak256(abi.encode("signers", signerEpoch, newSigners, newThreshold, nonce));
        if (_approve(h) >= threshold) {
            executed[h] = true;
            _setSigners(newSigners, newThreshold);
        }
    }

    /// @notice Approve new limits. Lowering them is as hard as raising them, so a single signer
    ///         can't freeze withdrawals by setting the daily limit to zero.
    function approveLimits(uint256 newVaultCap, uint256 newDailyLimit, uint256 nonce) external onlySigner {
        bytes32 h = keccak256(abi.encode("limits", signerEpoch, newVaultCap, newDailyLimit, nonce));
        if (_approve(h) >= threshold) {
            executed[h] = true;
            vaultCap = newVaultCap;
            dailyLimit = newDailyLimit;
            emit LimitsChanged(newVaultCap, newDailyLimit);
        }
    }

    /// @notice Any single signer can stop deposits and releases immediately.
    function pause() external onlySigner {
        if (paused) revert IsPaused();
        paused = true;
        emit Paused(msg.sender);
    }

    /// @notice Resuming takes `threshold` approvals.
    function approveUnpause(uint256 nonce) external onlySigner {
        if (!paused) revert NotPaused();
        bytes32 h = keccak256(abi.encode("unpause", signerEpoch, nonce));
        if (_approve(h) >= threshold) {
            executed[h] = true;
            paused = false;
            emit Unpaused();
        }
    }

    // ------------------------------------------------------------------ views

    function getSigners() external view returns (address[] memory) {
        return signers;
    }

    function hasApproved(bytes32 action, address signer) external view returns (bool) {
        return approved[action][signer];
    }

    // ------------------------------------------------------------------ internal

    function _approve(bytes32 h) private returns (uint256 n) {
        if (executed[h]) revert AlreadyExecuted();
        if (approved[h][msg.sender]) revert AlreadyApproved();
        approved[h][msg.sender] = true;
        n = ++approvals[h];
        emit ActionApproved(h, msg.sender, n);
    }

    function _setSigners(address[] memory newSigners, uint256 newThreshold) private {
        uint256 n = newSigners.length;
        // A strict majority, as on Tessarq.
        if (n == 0 || n > MAX_SIGNERS || newThreshold <= n / 2 || newThreshold > n) revert BadSignerSet();
        for (uint256 i = 0; i < signers.length; i++) {
            isSigner[signers[i]] = false;
        }
        for (uint256 i = 0; i < n; i++) {
            address s = newSigners[i];
            if (s == address(0) || isSigner[s]) revert BadSignerSet();
            isSigner[s] = true;
        }
        signers = newSigners;
        threshold = newThreshold;
        signerEpoch++;
        emit SignersChanged(newSigners, newThreshold, signerEpoch);
    }
}
