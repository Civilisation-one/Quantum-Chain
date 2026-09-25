// SPDX-License-Identifier: MIT
pragma solidity ^0.8.20;

import {ERC20} from "@openzeppelin/contracts/token/ERC20/ERC20.sol";
import {ERC20Permit} from "@openzeppelin/contracts/token/ERC20/extensions/ERC20Permit.sol";
import {Pausable} from "@openzeppelin/contracts/utils/Pausable.sol";
import {
    AccessControlDefaultAdminRules
} from "@openzeppelin/contracts/access/extensions/AccessControlDefaultAdminRules.sol";

/**
 * @title WrappedTSRQ (wTSRQ)
 * @notice 1:1 EVM representation of native TSRQ locked on Tessarq.
 *
 * - Minted only by the bridge role, once per Tessarq lock transaction (replay-protected).
 * - Redeemed by burning wTSRQ with a Tessarq destination address; the bridge then unlocks native TSRQ.
 * - Hard cap: 1,000,000,000 TSRQ (the native genesis supply), 9 decimals like native TSRQ.
 *
 * Bridge security is the weakest link: Tessarq validators sign with ML-DSA, which the EVM cannot
 * verify economically, so BRIDGE_ROLE must be held by a threshold committee attested by the
 * Tessarq validator set. See docs/CONTRACTS.md.
 */
contract WrappedTSRQ is ERC20, ERC20Permit, Pausable, AccessControlDefaultAdminRules {
    bytes32 public constant BRIDGE_ROLE = keccak256("BRIDGE_ROLE");
    bytes32 public constant PAUSER_ROLE = keccak256("PAUSER_ROLE");

    /// @notice Circuit breaker: maximum wTSRQ the bridge may mint per window.
    uint256 public constant MINT_WINDOW = 1 days;
    uint256 public mintLimitPerWindow;
    uint256 public mintedInWindow;
    uint64 public mintWindowStart;

    uint8 private constant DECIMALS = 9;
    uint256 public constant MAX_SUPPLY = 1_000_000_000 * 10 ** DECIMALS;

    /// @notice Tessarq lock transaction hashes already minted against.
    mapping(bytes32 => bool) public processedLocks;

    event BridgedIn(bytes32 indexed nativeLockTx, address indexed to, uint256 amount);
    event BridgedOut(address indexed from, bytes32 indexed nativeRecipient, uint256 amount);
    event MintLimitChanged(uint256 limit);

    error LockAlreadyProcessed(bytes32 nativeLockTx);
    error CapExceeded();
    error ZeroAmount();
    error ZeroRecipient();
    error MintRateLimited();

    constructor(address admin, uint48 adminTransferDelay, uint256 mintLimitPerWindow_)
        ERC20("Wrapped Tessarq", "wTSRQ")
        ERC20Permit("Wrapped Tessarq")
        AccessControlDefaultAdminRules(adminTransferDelay, admin)
    {
        mintLimitPerWindow = mintLimitPerWindow_;
        emit MintLimitChanged(mintLimitPerWindow_);
    }

    function decimals() public pure override returns (uint8) {
        return DECIMALS;
    }

    /// @notice Mint wTSRQ against a finalised Tessarq lock transaction.
    function bridgeMint(bytes32 nativeLockTx, address to, uint256 amount) external onlyRole(BRIDGE_ROLE) whenNotPaused {
        if (amount == 0) revert ZeroAmount();
        if (to == address(0)) revert ZeroRecipient();
        if (processedLocks[nativeLockTx]) revert LockAlreadyProcessed(nativeLockTx);
        if (totalSupply() + amount > MAX_SUPPLY) revert CapExceeded();
        if (block.timestamp >= mintWindowStart + MINT_WINDOW) {
            mintWindowStart = uint64(block.timestamp);
            mintedInWindow = 0;
        }
        if (mintedInWindow + amount > mintLimitPerWindow) revert MintRateLimited();
        mintedInWindow += amount;
        processedLocks[nativeLockTx] = true;
        _mint(to, amount);
        emit BridgedIn(nativeLockTx, to, amount);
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

    /// @notice Burn wTSRQ to redeem native TSRQ at `nativeRecipient` (a 32-byte Tessarq address).
    function bridgeBurn(uint256 amount, bytes32 nativeRecipient) external {
        if (amount == 0) revert ZeroAmount();
        if (nativeRecipient == bytes32(0)) revert ZeroRecipient();
        _burn(msg.sender, amount);
        emit BridgedOut(msg.sender, nativeRecipient, amount);
    }
}
