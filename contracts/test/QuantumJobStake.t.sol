// SPDX-License-Identifier: MIT
pragma solidity ^0.8.20;

import {Test} from "forge-std/Test.sol";
import {CivilisationOneD10} from "../src/CivilisationOneD10.sol";
import {WrappedQMC} from "../src/WrappedQMC.sol";
import {QuantumJobStake} from "../src/QuantumJobStake.sol";

contract StakeFixture is Test {
    uint256 constant MIN = 900_000; // 0.0009 wQMC at 9 decimals
    CivilisationOneD10 d10;
    WrappedQMC w;
    QuantumJobStake s;
    address admin = makeAddr("admin");
    address slasher = makeAddr("slasher");
    address pool = makeAddr("rewardsPool");
    bytes32 evidence;

    function setUpFixture() internal {
        vm.warp(1_750_000_000);
        d10 = new CivilisationOneD10(admin);
        w = new WrappedQMC(admin, 3 days);
        s = new QuantumJobStake(w, d10, admin, pool, MIN);
        vm.startPrank(admin);
        w.grantRole(w.BRIDGE_ROLE(), admin);
        s.grantRole(s.SLASHER_ROLE(), slasher);
        evidence = d10.registerCommitment(
            keccak256("q-node"),
            CivilisationOneD10.MessageType.DISPUTE,
            keccak256("forged job"),
            bytes32(0),
            uint64(block.timestamp),
            1
        );
        vm.stopPrank();
    }

    function fund(address who, uint256 amount) internal {
        vm.prank(admin);
        w.bridgeMint(keccak256(abi.encode(who, amount, block.timestamp)), who, amount);
        vm.prank(who);
        w.approve(address(s), type(uint256).max);
    }
}

contract QuantumJobStakeTest is StakeFixture {
    address op = makeAddr("operator");

    function setUp() public {
        setUpFixture();
        fund(op, 100e9);
    }

    function test_minimumStakeGatesEligibility() public {
        assertEq(s.minStake(), 0.0009e9);
        vm.prank(op);
        s.stake(MIN - 1);
        assertFalse(s.isEligible(op));
        vm.prank(op);
        s.stake(1);
        assertTrue(s.isEligible(op));
    }

    function test_slashIsCappedAtSevenPercentAndNeedsD10Evidence() public {
        vm.prank(op);
        s.stake(10e9);
        vm.startPrank(slasher);
        vm.expectRevert(QuantumJobStake.SlashTooLarge.selector);
        s.slash(op, 701, evidence);
        vm.expectRevert(QuantumJobStake.UnknownEvidence.selector);
        s.slash(op, 700, keccak256("not anchored"));
        s.slash(op, 700, evidence);
        vm.stopPrank();
        assertEq(s.remainingPenalty(op), 0.7e9);
    }

    function test_penaltyDripsOverTwentyThreeHourlyEpochs() public {
        vm.prank(op);
        s.stake(23e9);
        vm.prank(slasher);
        s.slash(op, 700, evidence); // 7% of 23 = 1.61 wQMC
        uint256 total = 1.61e9;
        assertTrue(s.isJailed(op));
        assertFalse(s.isEligible(op));
        assertEq(s.duePenalty(op), 0, "nothing due before the first epoch completes");

        vm.warp(block.timestamp + 1 hours);
        assertEq(s.duePenalty(op), total / 23);
        s.settle(op);
        assertEq(w.balanceOf(pool), total / 23);

        vm.warp(block.timestamp + 10 hours);
        s.settle(op);
        assertEq(w.balanceOf(pool), (total * 11) / 23);

        vm.warp(block.timestamp + 100 hours); // long after the drip: never more than the total
        s.settle(op);
        assertEq(w.balanceOf(pool), total);
        assertEq(s.remainingPenalty(op), 0);
        (uint256 staked,,) = s.positions(op);
        assertEq(staked, 23e9 - total);
        assertFalse(s.isJailed(op));
        assertTrue(s.isEligible(op));
    }

    function test_cannotEscapeSlashByUnstaking() public {
        vm.prank(op);
        s.stake(10e9);
        vm.prank(slasher);
        s.slash(op, 700, evidence);
        vm.startPrank(op);
        vm.expectRevert(QuantumJobStake.InsufficientStake.selector);
        s.requestUnstake(10e9); // penalty portion is frozen
        s.requestUnstake(9.3e9);
        uint256 t0 = block.timestamp;
        vm.warp(t0 + 2 hours);
        vm.expectRevert(QuantumJobStake.StakeFrozen.selector);
        s.withdraw(); // drip still running
        vm.warp(t0 + 24 hours - 1);
        vm.expectRevert(QuantumJobStake.NotReady.selector);
        s.withdraw(); // drip done, unbonding not yet
        vm.warp(t0 + 24 hours);
        s.withdraw();
        vm.stopPrank();
        assertEq(w.balanceOf(op), 90e9 + 9.3e9);
        assertEq(w.balanceOf(pool), 0.7e9);
    }

    function test_unbondingStakeRemainsSlashable() public {
        vm.startPrank(op);
        s.stake(10e9);
        s.requestUnstake(10e9);
        vm.stopPrank();
        vm.prank(slasher);
        s.slash(op, 500, evidence);
        vm.warp(block.timestamp + 24 hours);
        vm.prank(op);
        s.withdraw();
        assertEq(w.balanceOf(pool), 0.5e9);
        assertEq(w.balanceOf(op), 90e9 + 9.5e9);
    }

    function test_onlySlasherCanSlash() public {
        vm.prank(op);
        s.stake(10e9);
        vm.prank(op);
        vm.expectRevert();
        s.slash(op, 100, evidence);
    }

    function testFuzz_dripNeverExceedsSevenPercent(uint256 amount, uint256 bps, uint256 elapsed) public {
        amount = bound(amount, MIN, 100e9);
        bps = bound(bps, 1, 700);
        elapsed = bound(elapsed, 0, 1000 hours);
        vm.prank(op);
        s.stake(amount);
        vm.prank(slasher);
        try s.slash(op, bps, evidence) {}
            catch { // dust stakes can round to a zero penalty
            return;
        }
        vm.warp(block.timestamp + elapsed);
        s.settle(op);
        assertLe(w.balanceOf(pool), (amount * 700) / 10_000);
        uint256 epochs = elapsed / 1 hours > 23 ? 23 : elapsed / 1 hours;
        assertEq(w.balanceOf(pool), ((amount * bps) / 10_000 * epochs) / 23);
    }
}

/// Invariant: every wQMC held by the stake contract is accounted to some position, and every
/// wQMC that ever left went to its owner or the slash sink.
contract StakeHandler is Test {
    QuantumJobStake s;
    address slasher;
    bytes32 evidence;
    address[] public actors;
    uint256 public ghostDeposited;
    uint256 public ghostWithdrawn;

    constructor(QuantumJobStake s_, address slasher_, bytes32 evidence_, address[] memory actors_) {
        s = s_;
        slasher = slasher_;
        evidence = evidence_;
        actors = actors_;
    }

    function _actor(uint256 i) internal view returns (address) {
        return actors[i % actors.length];
    }

    function stake(uint256 i, uint256 amount) external {
        address a = _actor(i);
        amount = bound(amount, 1, 1e9);
        vm.prank(a);
        s.stake(amount);
        ghostDeposited += amount;
    }

    function unstake(uint256 i, uint256 amount) external {
        address a = _actor(i);
        (uint256 staked,,) = s.positions(a);
        uint256 free = staked > s.remainingPenalty(a) ? staked - s.remainingPenalty(a) : 0;
        if (free == 0) return;
        vm.prank(a);
        try s.requestUnstake(bound(amount, 1, free)) {} catch {}
    }

    function withdraw(uint256 i) external {
        address a = _actor(i);
        uint256 before = s.wqmc().balanceOf(a);
        vm.prank(a);
        try s.withdraw() {
            ghostWithdrawn += s.wqmc().balanceOf(a) - before;
        } catch {}
    }

    function slash(uint256 i, uint256 bps) external {
        vm.prank(slasher);
        try s.slash(_actor(i), bound(bps, 1, 700), evidence) {} catch {}
    }

    function warp(uint256 dt) external {
        vm.warp(block.timestamp + bound(dt, 0, 30 hours));
    }

    function settle(uint256 i) external {
        s.settle(_actor(i));
    }
}

contract QuantumJobStakeInvariant is StakeFixture {
    StakeHandler handler;
    address[] actors;

    function setUp() public {
        setUpFixture();
        for (uint256 i = 0; i < 3; i++) {
            address a = makeAddr(string(abi.encode("actor", i)));
            actors.push(a);
            fund(a, 1_000e9);
        }
        handler = new StakeHandler(s, slasher, evidence, actors);
        for (uint256 i = 0; i < actors.length; i++) {
            vm.prank(actors[i]);
            w.approve(address(s), type(uint256).max);
        }
        targetContract(address(handler));
    }

    function invariant_conservation() public view {
        uint256 held;
        for (uint256 i = 0; i < actors.length; i++) {
            (uint256 staked, uint256 unbonding,) = s.positions(actors[i]);
            held += staked + unbonding;
            assertLe(s.remainingPenalty(actors[i]), staked + unbonding, "penalty exceeds collateral");
        }
        assertEq(w.balanceOf(address(s)), held, "contract balance == sum of positions");
        assertEq(
            handler.ghostDeposited(), held + handler.ghostWithdrawn() + w.balanceOf(pool), "every wQMC accounted for"
        );
    }
}
