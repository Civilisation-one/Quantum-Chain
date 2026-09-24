// SPDX-License-Identifier: MIT
pragma solidity ^0.8.20;

import {ERC20} from "@openzeppelin/contracts/token/ERC20/ERC20.sol";
import {ERC20Permit} from "@openzeppelin/contracts/token/ERC20/extensions/ERC20Permit.sol";
import {Pausable} from "@openzeppelin/contracts/utils/Pausable.sol";
import {
    AccessControlDefaultAdminRules
} from "@openzeppelin/contracts/access/extensions/AccessControlDefaultAdminRules.sol";

/**
 * @title WrappedQMC (wQMC)
 * @notice 1:1 EVM representation of native QMC locked on the Quantum Mesh Chain.
 *
 * - Minted only by the bridge role, once per QMC lock transaction (replay-protected).
 * - Redeemed by burning wQMC with a QMC destination address; the bridge then unlocks native QMC.
 * - Hard cap: 1,000,000,000 QMC (the native genesis supply), 9 decimals like native QMC.
 *
 * Bridge security is the weakest link: QMC validators sign with ML-DSA, which the EVM cannot
 * verify economically, so BRIDGE_ROLE must be held by a threshold committee attested by the
 * QMC validator set. See docs/CONTRACTS.md.
 */
contract WrappedQMC is ERC20, ERC20Permit, Pausable, AccessControlDefaultAdminRules {
    bytes32 public constant BRIDGE_ROLE = keccak256("BRIDGE_ROLE");
    bytes32 public constant PAUSER_ROLE = keccak256("PAUSER_ROLE");

    /// @notice Circuit breaker: maximum wQMC the bridge may mint per window.
    uint256 public constant MINT_WINDOW = 1 days;
    uint256 public mintLimitPerWindow;
    uint256 public mintedInWindow;
    uint64 public mintWindowStart;

    uint8 private constant DECIMALS = 9;
    uint256 public constant MAX_SUPPLY = 1_000_000_000 * 10 ** DECIMALS;

    /// @notice QMC lock transaction hashes already minted against.
    mapping(bytes32 => bool) public processedLocks;

    event BridgedIn(bytes32 indexed qmcLockTx, address indexed to, uint256 amount);
    event BridgedOut(address indexed from, bytes32 indexed qmcRecipient, uint256 amount);
    event MintLimitChanged(uint256 limit);

    error LockAlreadyProcessed(bytes32 qmcLockTx);
    error CapExceeded();
    error ZeroAmount();
    error ZeroRecipient();
    error MintRateLimited();

    constructor(address admin, uint48 adminTransferDelay, uint256 mintLimitPerWindow_)
        ERC20("Wrapped QMC", "wQMC")
        ERC20Permit("Wrapped QMC")
        AccessControlDefaultAdminRules(adminTransferDelay, admin)
    {
        mintLimitPerWindow = mintLimitPerWindow_;
        emit MintLimitChanged(mintLimitPerWindow_);
    }

    function decimals() public pure override returns (uint8) {
        return DECIMALS;
    }

    /// @notice Mint wQMC against a finalised QMC lock transaction.
    function bridgeMint(bytes32 qmcLockTx, address to, uint256 amount) external onlyRole(BRIDGE_ROLE) whenNotPaused {
        if (amount == 0) revert ZeroAmount();
        if (to == address(0)) revert ZeroRecipient();
        if (processedLocks[qmcLockTx]) revert LockAlreadyProcessed(qmcLockTx);
        if (totalSupply() + amount > MAX_SUPPLY) revert CapExceeded();
        if (block.timestamp >= mintWindowStart + MINT_WINDOW) {
            mintWindowStart = uint64(block.timestamp);
            mintedInWindow = 0;
        }
        if (mintedInWindow + amount > mintLimitPerWindow) revert MintRateLimited();
        mintedInWindow += amount;
        processedLocks[qmcLockTx] = true;
        _mint(to, amount);
        emit BridgedIn(qmcLockTx, to, amount);
    }

    /// @notice Emergency stop for bridge minting (e.g. suspected committee compromise). Redemptions stay open.
    function pause() external onlyRole(PAUSER_ROLE) {
        _pause();
    }

    function unpause() external onlyRole(DEFAULT_ADMIN_ROLE) {
        _unpause();
    }

    function setMintLimit(uint256 limit) external onlyRole(DEFAULT_ADMIN_ROLE) {
        mintLimitPerWindow = limit;
        emit MintLimitChanged(limit);
    }

    /// @notice Burn wQMC to redeem native QMC at `qmcRecipient` (a 32-byte QMC address).
    function bridgeBurn(uint256 amount, bytes32 qmcRecipient) external {
        if (amount == 0) revert ZeroAmount();
        if (qmcRecipient == bytes32(0)) revert ZeroRecipient();
        _burn(msg.sender, amount);
        emit BridgedOut(msg.sender, qmcRecipient, amount);
    }
}
