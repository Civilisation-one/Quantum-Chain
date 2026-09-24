// SPDX-License-Identifier: MIT
pragma solidity ^0.8.20;

import {Script, console2} from "forge-std/Script.sol";
import {CivilisationOneD10} from "../src/CivilisationOneD10.sol";
import {WrappedQMC} from "../src/WrappedQMC.sol";
import {QuantumJobStake} from "../src/QuantumJobStake.sol";

/// Deploys the C1 contract system. Target: Ethereum Sepolia testnet (chain id 11155111), then Ethereum mainnet after an external audit.
/// Env: ADMIN (multisig recommended), REWARDS_POOL (slash sink), optional MIN_STAKE (default 0.0009 wQMC),
/// optional DAILY_MINT_LIMIT (default 10M wQMC per day).
/// Usage: forge script script/Deploy.s.sol --rpc-url $RPC --broadcast --account <keystore>
contract Deploy is Script {
    function run() external {
        address admin = vm.envAddress("ADMIN");
        address rewardsPool = vm.envAddress("REWARDS_POOL");
        uint256 minStake = vm.envOr("MIN_STAKE", uint256(900_000));

        vm.startBroadcast();
        CivilisationOneD10 d10 = new CivilisationOneD10(admin);
        uint256 dailyMintLimit = vm.envOr("DAILY_MINT_LIMIT", uint256(10_000_000e9)); // 1% of supply per day
        WrappedQMC wqmc = new WrappedQMC(admin, 3 days, dailyMintLimit);
        QuantumJobStake stake = new QuantumJobStake(wqmc, d10, admin, rewardsPool, minStake);
        vm.stopBroadcast();

        console2.log("C1-DePIN-D10 MessageCommitmentRegistry", address(d10));
        console2.log("wQMC", address(wqmc));
        console2.log("QuantumJobStake", address(stake));
    }
}
