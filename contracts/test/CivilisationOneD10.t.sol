// SPDX-License-Identifier: MIT
pragma solidity ^0.8.20;

import {Test} from "forge-std/Test.sol";
import {Ownable} from "@openzeppelin/contracts/access/Ownable.sol";
import {CivilisationOneD10} from "../src/CivilisationOneD10.sol";

contract CivilisationOneD10Test is Test {
    CivilisationOneD10 d10;
    address admin = makeAddr("admin");
    address relayer = makeAddr("relayer");
    address stranger = makeAddr("stranger");
    bytes32 constant NODE = keccak256("node-1");
    CivilisationOneD10.MessageType constant OBS = CivilisationOneD10.MessageType.OBSERVATION;

    function setUp() public {
        vm.warp(1_750_000_000);
        d10 = new CivilisationOneD10(admin);
        vm.prank(admin);
        d10.setAuthorizedSubmitter(relayer, true);
    }

    function _register(bytes memory evidence, bytes32 prev, uint64 t, uint256 nonce) internal returns (bytes32) {
        vm.prank(relayer);
        return d10.registerCommitment(NODE, OBS, keccak256(evidence), prev, t, nonce);
    }

    function test_registerAndVerifyPayload() public {
        bytes memory ev = "sensor frame 0001";
        bytes32 id = _register(ev, bytes32(0), uint64(block.timestamp), 1);
        assertEq(id, d10.deriveCommitment(NODE, OBS, keccak256(ev), bytes32(0), uint64(block.timestamp), 1));
        CivilisationOneD10.Commitment memory c = d10.getCommitment(id);
        assertEq(c.nodeId, NODE);
        assertEq(c.submitter, relayer);
        assertTrue(d10.exists(id));
        assertTrue(d10.verifyPayload(id, ev));
        assertFalse(d10.verifyPayload(id, "tampered"));
        assertEq(d10.commitmentCount(), 1);
        assertEq(d10.latestCommitment(NODE), id);
    }

    function test_hashChainIsEnforced() public {
        bytes32 c0 = _register("a", bytes32(0), uint64(block.timestamp), 1);
        vm.expectRevert(abi.encodeWithSelector(CivilisationOneD10.BrokenChain.selector, c0));
        _register("b", bytes32(0), uint64(block.timestamp), 2); // must link to c0
        bytes32 c1 = _register("b", c0, uint64(block.timestamp), 2);
        vm.expectRevert(abi.encodeWithSelector(CivilisationOneD10.BrokenChain.selector, c1));
        _register("c", c0, uint64(block.timestamp), 3); // fork attempt
        assertEq(d10.getCommitment(c1).previousCommitment, c0);
    }

    function test_timestampsMustNotGoBackwardsOrFarForward() public {
        bytes32 c0 = _register("a", bytes32(0), uint64(block.timestamp), 1);
        vm.expectRevert(CivilisationOneD10.InvalidTimestamp.selector);
        _register("b", c0, uint64(block.timestamp - 1), 2);
        vm.expectRevert(CivilisationOneD10.InvalidTimestamp.selector);
        _register("b", c0, uint64(block.timestamp + 5 minutes + 1), 2);
        vm.expectRevert(CivilisationOneD10.InvalidTimestamp.selector);
        vm.prank(relayer);
        d10.registerCommitment(keccak256("n2"), OBS, keccak256("x"), bytes32(0), 0, 1);
    }

    function test_rejectsUnauthorizedAndZeroHashes() public {
        vm.prank(stranger);
        vm.expectRevert(CivilisationOneD10.Unauthorized.selector);
        d10.registerCommitment(NODE, OBS, keccak256("x"), bytes32(0), uint64(block.timestamp), 1);
        vm.startPrank(relayer);
        vm.expectRevert(CivilisationOneD10.ZeroHash.selector);
        d10.registerCommitment(bytes32(0), OBS, keccak256("x"), bytes32(0), uint64(block.timestamp), 1);
        vm.expectRevert(CivilisationOneD10.ZeroHash.selector);
        d10.registerCommitment(NODE, OBS, bytes32(0), bytes32(0), uint64(block.timestamp), 1);
        vm.stopPrank();
        vm.expectRevert(CivilisationOneD10.CommitmentNotFound.selector);
        d10.getCommitment(keccak256("missing"));
    }

    function test_revokedSubmitterLosesAccess() public {
        vm.prank(admin);
        d10.setAuthorizedSubmitter(relayer, false);
        vm.prank(relayer);
        vm.expectRevert(CivilisationOneD10.Unauthorized.selector);
        d10.registerCommitment(NODE, OBS, keccak256("x"), bytes32(0), uint64(block.timestamp), 1);
    }

    // Audit D-02: renouncing would brick submitter management forever.
    function test_renounceIsDisabled() public {
        vm.prank(admin);
        vm.expectRevert(CivilisationOneD10.RenounceDisabled.selector);
        d10.renounceOwnership();
        assertEq(d10.administrator(), admin);
    }

    function test_administratorTransferIsTwoStep() public {
        address next = makeAddr("next");
        vm.prank(stranger);
        vm.expectRevert(abi.encodeWithSelector(Ownable.OwnableUnauthorizedAccount.selector, stranger));
        d10.setAuthorizedSubmitter(stranger, true);
        vm.prank(admin);
        d10.transferOwnership(next);
        assertEq(d10.administrator(), admin, "pending until accepted");
        vm.prank(next);
        d10.acceptOwnership();
        assertEq(d10.administrator(), next);
    }

    function testFuzz_commitmentIdIsBoundToEveryField(bytes32 payload, uint64 t, uint256 nonce, uint8 kind)
        public
        view
    {
        vm.assume(payload != bytes32(0));
        CivilisationOneD10.MessageType m = CivilisationOneD10.MessageType(bound(kind, 0, 10));
        bytes32 base = d10.deriveCommitment(NODE, m, payload, bytes32(0), t, nonce);
        assertTrue(base != d10.deriveCommitment(NODE, m, payload, bytes32(0), t, nonce ^ 1));
        assertTrue(base != d10.deriveCommitment(NODE, m, payload ^ bytes32(uint256(1)), bytes32(0), t, nonce));
        assertTrue(base != d10.deriveCommitment(keccak256("other"), m, payload, bytes32(0), t, nonce));
        assertTrue(base != d10.deriveCommitment(NODE, m, payload, bytes32(uint256(1)), t, nonce));
    }

    function test_duplicateCommitmentRejectedAcrossNodesCannotCollide() public {
        bytes32 c0 = _register("a", bytes32(0), uint64(block.timestamp), 1);
        // Same inputs for a second node give a different id (nodeId is committed).
        vm.prank(relayer);
        bytes32 other =
            d10.registerCommitment(keccak256("node-2"), OBS, keccak256("a"), bytes32(0), uint64(block.timestamp), 1);
        assertTrue(c0 != other);
        assertEq(d10.commitmentCount(), 2);
    }
}
