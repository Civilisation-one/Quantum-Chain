// SPDX-License-Identifier: MIT
pragma solidity ^0.8.20;

import {Script, console2} from "forge-std/Script.sol";
import {CivilisationOneD10} from "../src/CivilisationOneD10.sol";
import {WrappedCIV1} from "../src/WrappedCIV1.sol";
import {QuantumJobStake} from "../src/QuantumJobStake.sol";

/// Deploys the C1 contract system. Target: Ethereum Sepolia testnet (chain id 11155111), then Ethereum mainnet after an external audit.
/// Env: ADMIN (multisig recommended), REWARDS_POOL (slash sink), optional MIN_STAKE (default 0.0009 wCIV1),
/// optional DAILY_MINT_LIMIT (default 10M wCIV1 per day), optional D10 (reuse an already-deployed registry,
/// keeping its commitment history, instead of deploying a new one).
/// Usage: forge script script/Deploy.s.sol --rpc-url $RPC --broadcast --account <keystore>
contract Deploy is Script {
    function run() external {
        address admin = vm.envAddress("ADMIN");
        address rewardsPool = vm.envAddress("REWARDS_POOL");
        uint256 minStake = vm.envOr("MIN_STAKE", uint256(900_000));

        address existingD10 = vm.envOr("D10", address(0));

        vm.startBroadcast();
        CivilisationOneD10 d10 =
            existingD10 == address(0) ? new CivilisationOneD10(admin) : CivilisationOneD10(existingD10);
        uint256 dailyMintLimit = vm.envOr("DAILY_MINT_LIMIT", uint256(10_000_000e9)); // 1% of supply per day
        WrappedCIV1 wciv1 = new WrappedCIV1(admin, 3 days, dailyMintLimit);
        QuantumJobStake stake = new QuantumJobStake(wciv1, d10, admin, rewardsPool, minStake);
        vm.stopBroadcast();

        console2.log("C1-DePIN-D10 MessageCommitmentRegistry", address(d10));
        console2.log("wCIV1", address(wciv1));
        console2.log("QuantumJobStake", address(stake));
    }
}
