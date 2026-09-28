// SPDX-License-Identifier: MIT
pragma solidity ^0.8.20;

import {Script, console2} from "forge-std/Script.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {TessarqVault} from "../src/TessarqVault.sol";

/// Deploys TessarqVault on Base: Base Sepolia (chain id 84532) first, then Base mainnet (8453)
/// after the audit. USDC is Circle's native USDC on that chain.
///
/// Env: SIGNERS (comma-separated addresses of the bridge committee's Ethereum signers, in the same
/// order as on Tessarq), THRESHOLD (default 3), optional VAULT_CAP and DAILY_LIMIT in USDC base
/// units (defaults: 250,000 and 50,000 USDC), optional USDC (defaults by chain id).
/// Usage: forge script script/DeployVault.s.sol --rpc-url $RPC --broadcast --account <keystore>
contract DeployVault is Script {
    /// Circle's native USDC.
    address constant USDC_BASE = 0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913;
    address constant USDC_BASE_SEPOLIA = 0x036CbD53842c5426634e7929541eC2318f3dCF7e;

    function run() external {
        address usdc = vm.envOr("USDC", address(0));
        if (usdc == address(0)) {
            if (block.chainid == 8453) usdc = USDC_BASE;
            else if (block.chainid == 84532) usdc = USDC_BASE_SEPOLIA;
            else revert("set USDC for this chain");
        }
        address[] memory signers = vm.envAddress("SIGNERS", ",");
        uint256 threshold = vm.envOr("THRESHOLD", uint256(3));
        uint256 cap = vm.envOr("VAULT_CAP", uint256(250_000e6));
        uint256 daily = vm.envOr("DAILY_LIMIT", uint256(50_000e6));

        vm.startBroadcast();
        TessarqVault vault = new TessarqVault(IERC20(usdc), signers, threshold, cap, daily);
        vm.stopBroadcast();

        console2.log("chain id", block.chainid);
        console2.log("USDC", usdc);
        console2.log("TessarqVault", address(vault));
    }
}
